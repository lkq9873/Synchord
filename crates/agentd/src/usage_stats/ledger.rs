//! Keep the evidence behind counted tokens independently of the disposable
//! parser cache. Each scan counts live records first. Only a confirmed missing
//! file contributes its saved calls, with the same Seen as the live files.
mod legacy;
mod store;
#[cfg(test)]
mod tests;

use super::{Call, Calls, Parts, Reader, Seen, Tally, key, offset, record_sources, scan_roots};
use chrono::{FixedOffset, NaiveDate};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, OnceLock, PoisonError},
    time::SystemTime,
};
use synchord_protocol::{
    AgentKind, ResetUsageStatsParams, ResetUsageStatsResponse, RpcClient, RpcRequest, UsageGap,
    UsageLedgerInfo, UsageStatsResetMode,
};

const AGENTS: [AgentKind; 4] = [
    AgentKind::Claude,
    AgentKind::Grok,
    AgentKind::Muse,
    AgentKind::Antigravity,
];
const CORRUPT: &str = "The token usage ledger was damaged and rebuilt. Retained usage and earlier reset times may be missing.";
const LEGACY_GAP: &str =
    "Some previous usage cache entries could not be recovered. Deleted usage may be missing.";
const UNAVAILABLE: &str =
    "The token usage ledger is unavailable. Usage and reset times could not be verified.";
const RESET_FAILED: &str = "Could not reset the token usage ledger.";
const CODEX_RESET: &str = "Codex account usage cannot be reset.";

static LEDGER: OnceLock<Ledger> = OnceLock::new();

pub(super) fn initialize(state: &Path) {
    LEDGER.get_or_init(|| Ledger::new(state));
}

pub(super) fn get() -> &'static Ledger {
    LEDGER
        .get()
        .expect("initialized with the service state directory")
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Copy, Debug, Hash, Serialize, Deserialize)]
pub(super) struct SafetyCheck {
    pub(super) key: u64,
    /// Unix milliseconds, or the database modification time when absent.
    pub(super) at: Option<i64>,
    pub(super) count: u64,
}

#[derive(Clone, Copy)]
pub(super) struct FileUsage<'a> {
    pub(super) calls: &'a Calls,
    /// Grok Build's live reader picks one file per native session.
    pub(super) group: Option<u64>,
    /// Older Grok files give only a mutable session sum.
    pub(super) cumulative: bool,
    pub(super) unsplit: bool,
    pub(super) checks: &'a [SafetyCheck],
    pub(super) fallback_ms: Option<i64>,
    pub(super) incomplete: bool,
}

impl<'a> FileUsage<'a> {
    pub(super) fn new(calls: &'a Calls) -> Self {
        Self {
            calls,
            group: None,
            cumulative: false,
            unsplit: false,
            checks: &[],
            fallback_ms: None,
            incomplete: false,
        }
    }

    fn signature(self) -> u64 {
        let calls = self
            .calls
            .fingerprint
            .get_or_init(|| key((&self.calls.calls, &self.calls.models, &self.calls.sessions)));
        key((
            calls,
            self.group,
            self.cumulative,
            self.unsplit,
            self.checks,
            self.fallback_ms,
        ))
    }

    fn sum_key(self, path: Option<&Path>, model: Option<&str>) -> u64 {
        key(("grok-session-sum", self.group, path, model))
    }

    fn coverage_group(self, path: &Path) -> Option<u64> {
        self.group.or_else(|| self.cumulative.then(|| key(path)))
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Baseline {
    // Also excludes calls which an undated Antigravity database re-dates on
    // its next write. Stable IDs follow copies and branches.
    seen: BTreeSet<u64>,
    sums: BTreeMap<u64, Parts>,
}

fn baseline_id(path: &Path, index: usize, call: &Call) -> u64 {
    // The previous cache dated anonymous calls to seconds. Their position in
    // the same restored file still identifies them after a millisecond reparse.
    call.key
        .unwrap_or_else(|| key((path, index, call.at, call.model, call.session, call.parts)))
}

impl Baseline {
    fn observe(&mut self, path: &Path, file: FileUsage, since: i64, antigravity: bool) {
        let mut sums = BTreeMap::<u64, Parts>::new();
        for (index, call) in file.calls.calls.iter().enumerate() {
            if file.cumulative {
                let model = file
                    .calls
                    .models
                    .get(call.model as usize)
                    .map(String::as_str);
                for source in [Some(path), None] {
                    if source.is_none() && file.group.is_none() {
                        continue;
                    }
                    sums.entry(file.sum_key(source, model))
                        .or_default()
                        .add(call.parts);
                    sums.entry(file.sum_key(source, None))
                        .or_default()
                        .add(call.parts);
                }
            } else if antigravity || call.at.is_some_and(|at| at >= since.div_euclid(1000)) {
                self.seen.insert(baseline_id(path, index, call));
            }
        }
        for (id, parts) in sums {
            let known = self.sums.entry(id).or_default();
            known.add(parts.minus(*known));
        }
        self.seen.extend(file.checks.iter().map(|check| check.key));
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Policy {
    since: Option<i64>,
    baseline: Baseline,
    damaged: bool,
    legacy_gap: bool,
}

impl Policy {
    fn parts(&self, path: &Path, index: usize, call: &Call, file: FileUsage) -> Option<Parts> {
        let Some(since) = self.since else {
            return Some(call.parts);
        };
        let at = call
            .at?
            .checked_mul(1000)?
            .checked_add(i64::from(call.millis.unwrap_or(0)))?;
        if at < since || self.baseline.seen.contains(&baseline_id(path, index, call)) {
            return None;
        }
        let parts = call.parts;
        if file.cumulative {
            let model = file
                .calls
                .models
                .get(call.model as usize)
                .filter(|_| !file.unsplit)
                .map(String::as_str);
            let old = self
                .baseline
                .sums
                .get(&file.sum_key(Some(path), model))
                .or_else(|| self.baseline.sums.get(&file.sum_key(None, model)));
            if let Some(old) = old {
                return Some(parts.minus(*old));
            }
        }
        Some(parts)
    }
}

#[derive(Default)]
pub(super) struct Scan {
    pub(super) seen: Seen,
    policy: Policy,
    // One reset scan captures baseline evidence without changing live accounting.
    capturing: Option<(i64, bool)>,
    inventory: Option<store::Inventory>,
    // A session-only sum and itemized turns for the same Grok session overlap.
    cumulative_groups: HashSet<u64>,
    unsplit_groups: HashSet<u64>,
    group_totals: HashMap<u64, HashMap<String, Parts>>,
    // Anonymous calls still have a position within a source. Restore that
    // same path after deletion without introducing cross-file identities.
    anonymous: HashSet<u64>,
    observed: HashSet<PathBuf>,
}

impl Scan {
    pub(super) fn file(
        &mut self,
        root: &Path,
        path: &Path,
        file: FileUsage,
        tally: &mut Tally,
        offset: FixedOffset,
    ) -> bool {
        if let Some((since, antigravity)) = self.capturing {
            if !file.incomplete {
                self.observed.insert(path.to_owned());
            }
            self.policy.baseline.observe(path, file, since, antigravity);
            return false;
        }
        if file.group.is_some_and(|id| !self.seen.first(id)) {
            return false;
        }
        if self
            .inventory
            .as_ref()
            .is_some_and(|inventory| inventory.may_overlap_anonymous(path, file.incomplete))
        {
            for (index, call) in file
                .calls
                .calls
                .iter()
                .enumerate()
                .filter(|(_, call)| call.key.is_none())
            {
                self.anonymous.insert(baseline_id(path, index, call));
            }
        }
        if let Some(inventory) = &mut self.inventory
            && !file.incomplete
        {
            inventory.observe(root, path, file);
        }
        if let Some(group) = file.coverage_group(path) {
            if file.cumulative {
                self.cumulative_groups.insert(group);
            }
            if file.unsplit {
                self.unsplit_groups.insert(group);
            }
            let totals = self.group_totals.entry(group).or_default();
            for (index, call) in file.calls.calls.iter().enumerate() {
                if let Some(parts) = self.policy.parts(path, index, call, file) {
                    let model = file
                        .calls
                        .models
                        .get(call.model as usize)
                        .map_or("unknown", String::as_str);
                    totals.entry(model.to_owned()).or_default().add(parts);
                }
            }
        }
        let unreadable = tally.unreadable;
        let changed = if self.policy.since.is_none() {
            tally.count_cached(&file.calls.calls, file.calls, &mut self.seen, offset, false)
        } else {
            for (index, call) in file.calls.calls.iter().enumerate() {
                if call.key.is_none_or(|id| self.seen.first(id))
                    && let Some(parts) = self.policy.parts(path, index, call, file)
                {
                    tally.add_call(&Call { parts, ..*call }, file.calls, offset);
                }
            }
            false
        };
        if file.fallback_ms.is_some() {
            // Antigravity has always passed undated calls over silently.
            tally.unreadable = unreadable;
        }
        self.checks(file, tally, offset);
        changed
    }

    fn checks(&mut self, file: FileUsage, tally: &mut Tally, offset: FixedOffset) {
        for check in file.checks {
            let at = check.at.or(file.fallback_ms);
            if self.policy.since.is_some_and(|since| {
                at.is_none_or(|at| at < since) || self.policy.baseline.seen.contains(&check.key)
            }) {
                continue;
            }
            tally.record_safety_check(
                check.key,
                at.map(|ms| ms.div_euclid(1000)),
                check.count,
                &mut self.seen,
                offset,
            );
        }
    }

    fn retained(
        &mut self,
        path: &Path,
        file: FileUsage,
        tally: &mut Tally,
        offset: FixedOffset,
        today: Option<NaiveDate>,
        owners: &mut HashSet<String>,
    ) {
        // A session sum and a second snapshot of that session can overlap
        // without per-call IDs. Consume what the live file already supplies;
        // a shorter surviving copy must not erase the original's excess.
        let mut covered = file
            .coverage_group(path)
            .filter(|id| file.cumulative || self.cumulative_groups.contains(id))
            .and_then(|id| self.group_totals.get(&id).cloned())
            .unwrap_or_default();
        let mut whole_overlap = None;
        if let Some(group) = file.coverage_group(path) {
            if file.cumulative {
                self.cumulative_groups.insert(group);
            }
            if file.unsplit {
                self.unsplit_groups.insert(group);
            }
            if self.unsplit_groups.contains(&group) {
                let mut total = Parts::default();
                for parts in covered.values() {
                    total.add(*parts);
                }
                whole_overlap = Some(total);
            }
        }
        for (index, call) in file.calls.calls.iter().enumerate() {
            let Some(mut parts) = self.policy.parts(path, index, call, file) else {
                continue;
            };
            let model = file
                .calls
                .models
                .get(call.model as usize)
                .map_or("unknown", String::as_str);
            if let Some(overlap) = whole_overlap.as_mut().or_else(|| covered.get_mut(model)) {
                let recorded = parts;
                parts = parts.minus(*overlap);
                *overlap = overlap.minus(recorded);
            }
            let first = match call.key {
                Some(id) => self.seen.first(id),
                None => self.anonymous.insert(baseline_id(path, index, call)),
            };
            if !first {
                continue;
            }
            if let Some(day) = tally.add_call(&Call { parts, ..*call }, file.calls, offset) {
                if let Some(group) = file.coverage_group(path) {
                    self.group_totals
                        .entry(group)
                        .or_default()
                        .entry(model.to_owned())
                        .or_default()
                        .add(parts);
                }
                if today.is_none_or(|today| today == day) {
                    let session = call
                        .session
                        .and_then(|n| file.calls.sessions.get(n as usize));
                    owners.insert(session.cloned().unwrap_or_else(|| fallback_owner(path)));
                }
            }
        }
        self.checks(file, tally, offset);
    }
}

fn fallback_owner(path: &Path) -> String {
    // Muse child streams share their parent's directory.
    let owner = path
        .ancestors()
        .find(|dir| dir.file_name().is_some_and(|name| name == "subagent"))
        .and_then(Path::parent)
        .unwrap_or(path);
    owner.to_string_lossy().into_owned()
}

pub(super) struct Ledger {
    store: store::Store,
    // The same Agent's reads and resets are serial. A reset of several Agents
    // acquires these in AGENTS order, then commits every policy together.
    gates: [Mutex<()>; 4],
}

impl Ledger {
    pub(super) fn new(root: &Path) -> Self {
        Self {
            store: store::Store::new(root),
            gates: Default::default(),
        }
    }

    fn gate(&self, agent: AgentKind) -> MutexGuard<'_, ()> {
        lock(&self.gates[AGENTS.iter().position(|a| *a == agent).unwrap()])
    }

    pub(super) fn read(
        &self,
        agent: AgentKind,
        roots: &[PathBuf],
        offset: FixedOffset,
        reader: Reader,
        today: Option<&str>,
    ) -> (Result<Tally, UsageGap>, Option<UsageLedgerInfo>) {
        let _guard = self.gate(agent);
        let today = today.and_then(|day| day.parse().ok());
        let result = self.store.recovering(|| {
            self.store.import_prior(agent, roots)?;
            let (policy, inventory) = self.store.begin(agent, roots)?;
            let mut scan = Scan {
                policy,
                inventory: Some(inventory),
                ..Scan::default()
            };
            let live = scan_roots(roots, offset, reader, &mut scan);
            let mut inventory = scan.inventory.take().unwrap();
            let mut retained = Tally::default();
            let mut owners = HashSet::new();
            self.store.finish(agent, &mut inventory, |path, file| {
                scan.retained(path, file, &mut retained, offset, today, &mut owners);
            })?;
            let any = retained.totals.tokens() > 0 || retained.total_safety_checks() > 0;
            let result = match live {
                Ok(mut tally) => {
                    tally.merge(retained);
                    Ok(tally)
                }
                Err(gap) if any => {
                    retained.unreadable += u64::from(gap == UsageGap::Unreadable);
                    Ok(retained)
                }
                other => other,
            };
            let warning = if scan.policy.damaged {
                Some(CORRUPT.to_owned())
            } else {
                scan.policy.legacy_gap.then(|| LEGACY_GAP.to_owned())
            };
            let info = (!owners.is_empty() || scan.policy.since.is_some() || warning.is_some())
                .then(|| UsageLedgerInfo {
                    deleted_conversations: u32::try_from(owners.len()).unwrap_or(u32::MAX),
                    counting_from_unix_ms: scan.policy.since,
                    warning,
                });
            Ok((result, info))
        });
        result.unwrap_or_else(|error| {
            eprintln!("token usage ledger: {error}");
            (
                Err(UsageGap::Unreadable),
                Some(UsageLedgerInfo {
                    warning: Some(UNAVAILABLE.to_owned()),
                    ..Default::default()
                }),
            )
        })
    }

    fn reset(&self, params: ResetUsageStatsParams) -> store::Result<ResetUsageStatsResponse> {
        let agents: Vec<_> = AGENTS
            .into_iter()
            .filter(|agent| params.agent.is_none_or(|a| a == *agent))
            .collect();
        let _guards: Vec<_> = agents.iter().map(|agent| self.gate(*agent)).collect();
        let others: Vec<_> = params
            .other_homes
            .iter()
            .map(|home| PathBuf::from(home.as_str()))
            .collect();
        self.store.recovering(|| {
            let now = || {
                i64::try_from(
                    SystemTime::now()
                        .duration_since(SystemTime::UNIX_EPOCH)
                        .map_err(io::Error::other)?
                        .as_millis(),
                )
                .map_err(io::Error::other)
            };
            let start = now()?;
            let mut policies = Vec::new();
            for (agent, mut roots, reader, ..) in record_sources(&others) {
                if !agents.contains(&agent) {
                    continue;
                }
                self.store.import_prior(agent, &roots)?;
                if params.mode == UsageStatsResetMode::FromNow {
                    for root in self.store.roots(agent)? {
                        if !roots.contains(&root) {
                            roots.push(root);
                        }
                    }
                    let mut scan = Scan {
                        capturing: Some((start, agent == AgentKind::Antigravity)),
                        ..Scan::default()
                    };
                    let _ = scan_roots(&roots, offset(0), reader, &mut scan);

                    policies.push((agent, scan.policy, scan.observed));
                }
            }
            let at = now()?;
            for (_, policy, _) in &mut policies {
                policy.since = Some(at);
            }
            self.store.reset(&agents, &mut policies)?;
            Ok(ResetUsageStatsResponse {
                agents: agents.clone(),
                mode: params.mode,
                reset_at_unix_ms: at,
            })
        })
    }
}

pub(super) async fn handle_reset(
    client: &RpcClient,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    let params: ResetUsageStatsParams = match serde_json::from_value(request.params) {
        Ok(params) => params,
        Err(error) => {
            client
                .respond_error(request.id, -32602, format!("invalid params: {error}"))
                .await?;
            return Ok(true);
        }
    };
    if params.agent == Some(AgentKind::Codex) {
        client
            .respond_error(request.id, -32602, CODEX_RESET)
            .await?;
    } else {
        match tokio::task::spawn_blocking(move || get().reset(params)).await {
            Ok(Ok(answer)) => {
                client
                    .respond_success(request.id, serde_json::to_value(answer)?)
                    .await?
            }
            _ => {
                client
                    .respond_error(request.id, -32603, RESET_FAILED)
                    .await?
            }
        }
    }
    Ok(true)
}
