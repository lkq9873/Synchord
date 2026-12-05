//! Tokens per Agent and per day for the usage page, from what each Agent
//! records: Codex's account (the numbers its own app shows) and the session
//! records Claude Code, Grok Build, Muse Code and Antigravity keep where
//! Synchord runs them. Nothing here starts a conversation or calls a model.
//! File continuation state and day/hour/model summaries are kept in memory
//! and in a disposable cache under Synchord's own state ([`kept`], [`disk`]).
//! [`ledger`] keeps measured usage through source deletion and owns reset boundaries.
//! `usage.today` reads local records only; it never starts an Agent/account probe.
mod antigravity;
#[cfg(test)]
mod cache_tests;
mod disk;
mod kept;
mod ledger;
pub(crate) use antigravity::{
    copy_path as antigravity_copy_path, record_copy as record_antigravity_copy,
};
use ledger::{FileUsage, Scan};

pub(crate) fn initialize(state: &Path) {
    disk::initialize(state);
    ledger::initialize(state);
}

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock, PoisonError},
    time::Duration,
};

use chrono::{DateTime, FixedOffset, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use synchord_protocol::{
    AgentKind, AgentPath, AgentUsageStats, AgentUsageToday, ReadUsageStatsParams,
    ReadUsageStatsResponse, ReadUsageTodayResponse, RpcClient, RpcRequest, UsageByModel,
    UsageCounts, UsageDay, UsageDayModel, UsageGap, UsageHour, UsageSessionDay, UsageSource,
};

use crate::{
    agent_extensions::probe,
    agent_registry::{launch_for, resolve_executable},
};
use kept::{LineFiles, WholeFiles};

/// Deep enough for Muse's `YYYY/MM/DD/<session>/subagent/<child>/session.jsonl`.
const MAX_DEPTH: usize = 7;
/// A record file larger than this is not a session's; it is passed over.
const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
const CODEX_LIMIT: Duration = Duration::from_secs(20);
const READ_BUFFER: usize = 1 << 20;

pub(crate) async fn handle_request(
    client: &RpcClient,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    if request.method == "usageStats.reset" {
        return ledger::handle_reset(client, request).await;
    }
    let params = match serde_json::from_value::<ReadUsageStatsParams>(request.params) {
        Ok(params) => params,
        Err(error) => {
            client
                .respond_error(request.id, -32602, format!("invalid params: {error}"))
                .await?;
            return Ok(true);
        }
    };
    let others = params
        .other_homes
        .iter()
        .map(|home| PathBuf::from(home.as_str()))
        .collect::<Vec<_>>();
    let today = request.method == "usage.today";
    let date = today.then(|| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        DateTime::from_timestamp(now.as_secs() as i64, 0)
            .unwrap()
            .with_timezone(&offset(params.utc_offset_minutes))
            .format("%Y-%m-%d")
            .to_string()
    });
    match read(
        params.utc_offset_minutes,
        others,
        params.agents,
        date.as_deref(),
    )
    .await
    {
        Some((response, safety_check_days)) => {
            let response = match date {
                Some(date) => {
                    serde_json::to_value(today_response(response, date, &safety_check_days))?
                }
                None => serde_json::to_value(response)?,
            };
            client.respond_success(request.id, response).await?;
        }
        None => {
            client
                .respond_error(request.id, -32603, "Could not read the usage records.")
                .await?;
        }
    }
    Ok(true)
}

fn offset(minutes: i32) -> FixedOffset {
    minutes
        .checked_mul(60)
        .and_then(FixedOffset::east_opt)
        .unwrap_or_else(|| FixedOffset::east_opt(0).unwrap())
}

fn today_response(
    response: ReadUsageStatsResponse,
    date: String,
    antigravity_safety_check_days: &BTreeMap<String, u64>,
) -> ReadUsageTodayResponse {
    let agents = response
        .agents
        .into_iter()
        .map(|stats| {
            let mut counts = UsageCounts {
                input: stats.totals.input.map(|_| 0),
                cached: stats.totals.cached.map(|_| 0),
                cache_writes: stats.totals.cache_writes.map(|_| 0),
                output: stats.totals.output.map(|_| 0),
                reasoning: stats.totals.reasoning.map(|_| 0),
                ..UsageCounts::default()
            };
            for day in stats.day_models.iter().filter(|day| day.date == date) {
                counts.tokens = counts.tokens.saturating_add(day.counts.tokens);
                for (sum, part) in [
                    (&mut counts.input, day.counts.input),
                    (&mut counts.cached, day.counts.cached),
                    (&mut counts.cache_writes, day.counts.cache_writes),
                    (&mut counts.output, day.counts.output),
                    (&mut counts.reasoning, day.counts.reasoning),
                ] {
                    if let (Some(sum), Some(part)) = (sum, part) {
                        *sum = sum.saturating_add(part);
                    }
                }
            }
            let mut notes = if stats.agent == AgentKind::Antigravity && stats.unavailable.is_none()
            {
                let checks = antigravity_safety_check_days
                    .get(&date)
                    .copied()
                    .unwrap_or(0);
                antigravity_notes(checks, true)
            } else {
                Vec::new()
            };
            if let Some(warning) = stats.ledger.as_ref().and_then(|info| info.warning.as_ref()) {
                notes.push(warning.clone());
            }
            AgentUsageToday {
                agent: stats.agent,
                source: stats.source,
                counts,
                unavailable: stats.unavailable,
                unreadable: stats.unreadable,
                notes,
                ledger: stats.ledger,
            }
        })
        .collect();
    ReadUsageTodayResponse { date, agents }
}

/// Reads one root of an Agent's records, skipping what `Seen` already
/// counted under another.
type Reader = fn(&Path, FixedOffset, &mut Scan) -> Result<Tally, UsageGap>;

/// What one Agent's records have counted, across its roots: the same
/// conversation can be kept in both -- Claude's desktop app keeps a copy of
/// the transcripts of the sessions it runs in WSL -- and counts once. The
/// records' keys are kept as their hashes ([`key`]).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Seen(HashSet<u64>);

impl Seen {
    /// Whether `key` is counted for the first time.
    fn first(&mut self, key: u64) -> bool {
        self.0.insert(key)
    }
}

/// A record's key as `Seen` keeps it.
fn key(of: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    of.hash(&mut hasher);
    hasher.finish()
}

/// Where an Agent keeps its records: under its own home, and under each other
/// home the desktop names -- the Windows user's, for the Agents run there
/// outside Synchord -- at the same place.
fn roots(own: Option<PathBuf>, others: &[PathBuf], relative: &str) -> Vec<PathBuf> {
    own.into_iter()
        .chain(others.iter().map(|home| home.join(relative)))
        .collect()
}

/// One Agent's records under each of its roots, added together. A root that
/// is not there is skipped; none there is no records; one that cannot be read
/// is counted, and is the answer only when no other could be.
fn across(roots: &[PathBuf], offset: FixedOffset, read: Reader) -> Result<Tally, UsageGap> {
    scan_roots(roots, offset, read, &mut Scan::default())
}

fn scan_roots(
    roots: &[PathBuf],
    offset: FixedOffset,
    read: Reader,
    scan: &mut Scan,
) -> Result<Tally, UsageGap> {
    let mut found: Option<Tally> = None;
    let mut unreadable = 0;
    for root in roots {
        match read(root, offset, scan) {
            Ok(tally) => match &mut found {
                Some(found) => found.merge(tally),
                None => found = Some(tally),
            },
            Err(UsageGap::NoRecords) => {}
            Err(_) => unreadable += 1,
        }
    }
    match found {
        Some(mut tally) => {
            tally.unreadable += unreadable;
            Ok(tally)
        }
        None if unreadable > 0 => Err(UsageGap::Unreadable),
        None => Err(UsageGap::NoRecords),
    }
}

type RecordSource = (AgentKind, Vec<PathBuf>, Reader, bool, bool);

fn record_sources(others: &[PathBuf]) -> [RecordSource; 4] {
    // Each: where, how it reads, and whether it counts thinking and cache
    // writes apart.
    [
        (
            AgentKind::Claude,
            roots(claude_projects(), others, ".claude/projects"),
            claude,
            false,
            true,
        ),
        (
            AgentKind::Grok,
            roots(crate::grok_update::grok_home(), others, ".grok")
                .iter()
                .flat_map(|home| grok_roots(home))
                .collect(),
            grok,
            true,
            false,
        ),
        (
            AgentKind::Muse,
            roots(muse_sessions(), others, ".local/share/muse/sessions"),
            muse,
            true,
            false,
        ),
        (
            AgentKind::Antigravity,
            roots(antigravity::gemini_home(), others, ".gemini"),
            antigravity::antigravity,
            true,
            true,
        ),
    ]
}

/// The Agents in `agents`, or every one when it names none. Each Agent's
/// records are read at once beside the others'.
async fn read(
    utc_offset_minutes: i32,
    others: Vec<PathBuf>,
    agents: Vec<AgentKind>,
    today: Option<&str>,
) -> Option<(ReadUsageStatsResponse, BTreeMap<String, u64>)> {
    let offset = offset(utc_offset_minutes);
    let asked = |agent| agents.is_empty() || agents.contains(&agent);
    let reading = record_sources(&others)
        .into_iter()
        .filter(|(agent, ..)| asked(*agent))
        .map(|(agent, roots, read, reasoning, cache_writes)| {
            let today = today.map(str::to_owned);
            tokio::task::spawn_blocking(move || {
                let (tally, info) =
                    ledger::get().read(agent, &roots, offset, read, today.as_deref());
                let (mut stats, days) = match tally {
                    Ok(tally) => {
                        let days = tally.safety_check_days.clone();
                        (tally.stats(agent, reasoning, cache_writes), days)
                    }
                    Err(gap) => (
                        unavailable(agent, UsageSource::Records, gap),
                        BTreeMap::new(),
                    ),
                };
                if let Some(warning) = info.as_ref().and_then(|info| info.warning.as_ref()) {
                    stats.notes.push(warning.clone());
                    if stats.unavailable.is_some() {
                        stats.unavailable = Some(UsageGap::Unreadable);
                    } else {
                        stats.unreadable = Some(stats.unreadable.unwrap_or(0).saturating_add(1));
                    }
                }
                stats.ledger = info;
                (stats, days)
            })
        })
        .collect::<Vec<_>>();
    let mut stats = Vec::new();
    let mut safety_check_days: BTreeMap<String, u64> = BTreeMap::new();
    if asked(AgentKind::Codex) {
        let codex_roots = roots(codex_sessions(), &others, ".codex/sessions");
        let codex_records =
            tokio::task::spawn_blocking(move || across(&codex_roots, offset, codex_local));
        if today.is_none() {
            let (codex, codex_records) = tokio::join!(codex(), codex_records);
            stats.push(with_local_models(codex, codex_records.ok()?));
        } else {
            stats.push(match codex_records.await.ok()? {
                Ok(tally) => tally.stats(AgentKind::Codex, true, false),
                Err(gap) => unavailable(AgentKind::Codex, UsageSource::Records, gap),
            });
        }
    }
    for agent in reading {
        let (stat, days) = agent.await.ok()?;
        for (day, count) in days {
            let entry = safety_check_days.entry(day).or_default();
            *entry = (*entry).saturating_add(count);
        }
        stats.push(stat);
    }
    Some((ReadUsageStatsResponse { agents: stats }, safety_check_days))
}

/// Codex's account has no split by model; its session records on this
/// computer do, for what ran here. Those give the models, said as such; and
/// when the account does not report at all, the records are the numbers.
fn with_local_models(account: AgentUsageStats, local: Result<Tally, UsageGap>) -> AgentUsageStats {
    let Ok(local) = local else {
        return account;
    };
    if local.totals.tokens() == 0 {
        return account;
    }
    let local = local.stats(AgentKind::Codex, true, false);
    if account.unavailable.is_some() {
        return local;
    }
    AgentUsageStats {
        models: local.models,
        models_from: Some(UsageSource::Records),
        hours: local.hours,
        hours_from: Some(UsageSource::Records),
        day_models: local.day_models,
        ..account
    }
}

fn unavailable(agent: AgentKind, source: UsageSource, gap: UsageGap) -> AgentUsageStats {
    AgentUsageStats {
        agent,
        source,
        unavailable: Some(gap),
        days: Vec::new(),
        totals: UsageCounts::default(),
        models: Vec::new(),
        models_from: None,
        hours: Vec::new(),
        hours_from: None,
        day_models: Vec::new(),
        sessions: None,
        session_days: Vec::new(),
        longest_turn_seconds: None,
        unreadable: None,
        notes: Vec::new(),
        ledger: None,
    }
}

/// Where an Agent keeps its records, if it keeps any here: missing is no
/// records rather than none used, and unreadable is said as such.
fn records_root(root: &Path) -> Result<(), UsageGap> {
    match fs::read_dir(root) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(UsageGap::NoRecords),
        Err(_) => Err(UsageGap::Unreadable),
    }
}

/// Codex counts usage on its account, as `account/usage/read` answers for
/// the Codex app's own statistics: every device, a day as Codex dates it.
async fn codex() -> AgentUsageStats {
    let gap = |gap| unavailable(AgentKind::Codex, UsageSource::Account, gap);
    let Some(path) = resolve_executable(&launch_for(AgentKind::Codex).command) else {
        return gap(UsageGap::NotInstalled);
    };
    let Ok(workspace) = AgentPath::new(std::env::temp_dir().to_string_lossy().into_owned()) else {
        return gap(UsageGap::NotReported);
    };
    let answer = async {
        let reader = probe::CodexProbe::start(&path, &workspace).await?;
        probe::rpc_call_within(&reader.rpc, "account/usage/read", json!({}), CODEX_LIMIT).await
    }
    .await;
    answer
        .ok()
        .and_then(|answer| codex_account(&answer))
        .unwrap_or_else(|| gap(UsageGap::NotReported))
}

fn codex_account(answer: &Value) -> Option<AgentUsageStats> {
    let mut days = BTreeMap::<String, u64>::new();
    for bucket in answer.get("dailyUsageBuckets")?.as_array()? {
        let date = bucket.get("startDate")?.as_str()?;
        NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
        let tokens = bucket.get("tokens")?.as_u64()?;
        if tokens > 0 {
            let day = days.entry(date.to_owned()).or_default();
            *day = day.saturating_add(tokens);
        }
    }
    let counted = days
        .values()
        .fold(0u64, |sum, tokens| sum.saturating_add(*tokens));
    let tokens = answer
        .pointer("/summary/lifetimeTokens")
        .and_then(Value::as_u64)
        .unwrap_or(counted);
    // The Codex app's "longest running turn".
    let longest = answer
        .pointer("/summary/longestRunningTurnSec")
        .and_then(|seconds| {
            seconds.as_u64().or_else(|| {
                seconds
                    .as_f64()
                    .filter(|seconds| *seconds >= 0.0)
                    .map(|seconds| seconds.round() as u64)
            })
        })
        .filter(|seconds| *seconds > 0);
    Some(AgentUsageStats {
        agent: AgentKind::Codex,
        source: UsageSource::Account,
        unavailable: None,
        days: days
            .into_iter()
            .map(|(date, tokens)| UsageDay { date, tokens })
            .collect(),
        totals: UsageCounts {
            tokens,
            ..UsageCounts::default()
        },
        models: Vec::new(),
        models_from: None,
        hours: Vec::new(),
        hours_from: None,
        day_models: Vec::new(),
        sessions: None,
        session_days: Vec::new(),
        longest_turn_seconds: longest,
        unreadable: None,
        notes: Vec::new(),
        ledger: None,
    })
}

/// One model call's tokens. `input` includes what a cache supplied and what
/// was written to it, and `output` includes thinking.
#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
struct Parts {
    input: u64,
    cached: u64,
    cache_writes: u64,
    output: u64,
    reasoning: u64,
}

impl Parts {
    fn minus(self, other: Self) -> Self {
        Self {
            input: self.input.saturating_sub(other.input),
            cached: self.cached.saturating_sub(other.cached),
            cache_writes: self.cache_writes.saturating_sub(other.cache_writes),
            output: self.output.saturating_sub(other.output),
            reasoning: self.reasoning.saturating_sub(other.reasoning),
        }
    }

    fn tokens(self) -> u64 {
        self.input.saturating_add(self.output)
    }

    fn add(&mut self, other: Self) {
        self.input = self.input.saturating_add(other.input);
        self.cached = self.cached.saturating_add(other.cached);
        self.cache_writes = self.cache_writes.saturating_add(other.cache_writes);
        self.output = self.output.saturating_add(other.output);
        self.reasoning = self.reasoning.saturating_add(other.reasoning);
    }
}

/// One model call as its record says it, before it is counted: once across
/// every file and root, the first time its key is met.
#[derive(Clone, Copy, Debug, Hash, Serialize, Deserialize)]
struct Call {
    key: Option<u64>,
    /// Seconds since the epoch. A call its record does not date is
    /// unreadable, unless it repeats one counted before.
    at: Option<i64>,
    /// Fraction of the second for the reset boundary, where the record supplies it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    millis: Option<u16>,
    /// Its model and its conversation, by their place in the file's names.
    model: u32,
    session: Option<u32>,
    parts: Parts,
}

/// A record file's calls in order, and the names they use.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Calls {
    calls: Vec<Call>,
    models: Vec<String>,
    sessions: Vec<String>,
    summary: Mutex<Option<Summary>>,
    #[serde(skip)]
    fingerprint: OnceLock<u64>,
}

impl Clone for Calls {
    fn clone(&self) -> Self {
        Self {
            calls: self.calls.clone(),
            fingerprint: OnceLock::new(),
            models: self.models.clone(),
            sessions: self.sessions.clone(),
            summary: Mutex::new(
                self.summary
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone(),
            ),
        }
    }
}

/// Per-file day/hour/model totals and the keys required for cross-home
/// deduplication. A normal append counts only calls after `processed`.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Summary {
    offset: i32,
    growth: bool,
    processed: usize,
    tally: Tally,
    seen: Seen,
}

impl Calls {
    fn call(
        &mut self,
        key: Option<u64>,
        at: Option<i64>,
        model: &str,
        session: Option<&str>,
        parts: Parts,
    ) -> Call {
        self.fingerprint.take();
        Call {
            millis: None,
            key,
            at,
            model: place(&mut self.models, model),
            session: session.map(|session| place(&mut self.sessions, session)),
            parts,
        }
    }

    fn push(
        &mut self,
        key: Option<u64>,
        at: Option<i64>,
        model: &str,
        session: Option<&str>,
        parts: Parts,
    ) {
        let call = self.call(key, at, model, session, parts);
        self.calls.push(call);
    }

    fn push_millis(
        &mut self,
        key: Option<u64>,
        at_ms: Option<i64>,
        model: &str,
        session: Option<&str>,
        parts: Parts,
    ) {
        let mut call = self.call(
            key,
            at_ms.map(|ms| ms.div_euclid(1000)),
            model,
            session,
            parts,
        );
        call.millis = at_ms.map(|ms| ms.rem_euclid(1000) as u16);
        self.calls.push(call);
    }
}

/// Where `name` is among `names`, added when it is not there yet.
fn place(names: &mut Vec<String>, name: &str) -> u32 {
    let at = names
        .iter()
        .position(|known| known == name)
        .unwrap_or_else(|| {
            names.push(name.to_owned());
            names.len() - 1
        });
    u32::try_from(at).unwrap_or(u32::MAX)
}

/// What one Agent's records add up to.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Tally {
    days: BTreeMap<String, u64>,
    /// Each hour's tokens, `YYYY-MM-DDTHH`, where a record says when.
    hours: BTreeMap<String, u64>,
    /// Each day's parts by model.
    #[serde(with = "model_days")]
    day_models: BTreeMap<(String, String), Parts>,
    totals: Parts,
    models: HashMap<String, Parts>,
    /// Each conversation with usage, by its name, and its place in the
    /// order they were met.
    sessions: HashMap<String, u32>,
    /// Each day's conversations, by their place.
    session_days: BTreeMap<String, BTreeSet<u32>>,
    /// Records passed over because they could not be read.
    unreadable: u64,
    /// Antigravity Auto safety-model checks (`PolicyGuardian`) by reader day;
    /// omitted from recorded conversation modelUsage token totals.
    #[serde(default)]
    safety_check_days: BTreeMap<String, u64>,
    /// Antigravity Auto safety-model checks on steps without a timestamp.
    #[serde(default)]
    undated_safety_checks: u64,
}

impl Tally {
    /// Use a file's accumulated counts when none of its identities was seen
    /// earlier. Copies with overlapping identities retain the exact original
    /// first-record-wins behavior by counting their calls individually.
    fn count_cached(
        &mut self,
        calls: &[Call],
        names: &Calls,
        seen: &mut Seen,
        offset: FixedOffset,
        growth: bool,
    ) -> bool {
        #[cfg(test)]
        if cache_tests::uncached() {
            self.count(calls, names, seen, offset);
            return false;
        }
        let mut kept = names.summary.lock().unwrap_or_else(PoisonError::into_inner);
        let reset = kept.as_ref().is_none_or(|summary| {
            summary.offset != offset.local_minus_utc()
                || summary.growth != growth
                || summary.processed > calls.len()
        });
        if reset {
            *kept = Some(Summary {
                offset: offset.local_minus_utc(),
                growth,
                processed: 0,
                tally: Tally::default(),
                seen: Seen::default(),
            });
        }
        let summary = kept.as_mut().unwrap();
        let changed = reset || summary.processed != calls.len();
        summary.tally.count(
            &calls[summary.processed..],
            names,
            &mut summary.seen,
            offset,
        );
        summary.processed = calls.len();
        if seen.0.is_disjoint(&summary.seen.0) {
            seen.0.extend(&summary.seen.0);
            self.merge(summary.tally.clone());
        } else {
            self.count(calls, names, seen, offset);
        }
        changed
    }

    /// `at`: the reader's hour (`YYYY-MM-DDTHH`, from `hour_of`), or only
    /// its day where a record says no more.
    fn add(&mut self, at: String, model: &str, parts: Parts) {
        if parts.tokens() == 0 {
            return;
        }
        let day = at.get(..10).unwrap_or(&at).to_owned();
        if at.len() > 10 {
            let tokens = self.hours.entry(at).or_default();
            *tokens = tokens.saturating_add(parts.tokens());
        }
        self.day_models
            .entry((day.clone(), model.to_owned()))
            .or_default()
            .add(parts);
        let tokens = self.days.entry(day).or_default();
        *tokens = tokens.saturating_add(parts.tokens());
        self.totals.add(parts);
        self.models.entry(model.to_owned()).or_default().add(parts);
    }

    /// A conversation `name` with usage on `day`.
    fn session(&mut self, name: &str, day: &str) {
        let next = u32::try_from(self.sessions.len()).unwrap_or(u32::MAX);
        let place = match self.sessions.get(name) {
            Some(place) => *place,
            None => {
                self.sessions.insert(name.to_owned(), next);
                next
            }
        };
        match self.session_days.get_mut(day) {
            Some(places) => {
                places.insert(place);
            }
            None => {
                self.session_days
                    .insert(day.to_owned(), BTreeSet::from([place]));
            }
        }
    }

    /// `calls` of a file whose names are `names`, each counted the first
    /// time it is met.
    fn count(&mut self, calls: &[Call], names: &Calls, seen: &mut Seen, offset: FixedOffset) {
        for call in calls {
            if call.key.is_none_or(|key| seen.first(key)) {
                self.add_call(call, names, offset);
            }
        }
    }

    fn add_call(&mut self, call: &Call, names: &Calls, offset: FixedOffset) -> Option<NaiveDate> {
        let Some(at) = call.at.and_then(|at| DateTime::from_timestamp(at, 0)) else {
            self.unreadable += 1;
            return None;
        };
        let hour = hour_of(at.fixed_offset(), offset);
        if call.parts.tokens() > 0
            && let Some(session) = call
                .session
                .and_then(|place| names.sessions.get(place as usize))
        {
            self.session(session, hour.get(..10).unwrap_or(&hour));
        }
        let model = names
            .models
            .get(call.model as usize)
            .map_or("unknown", String::as_str);
        let date = at.with_timezone(&offset).date_naive();
        self.add(hour, model, call.parts);
        (call.parts.tokens() > 0).then_some(date)
    }

    fn record_safety_check(
        &mut self,
        check_key: u64,
        at: Option<i64>,
        count: u64,
        seen: &mut Seen,
        offset: FixedOffset,
    ) {
        if count == 0 || !seen.first(check_key) {
            return;
        }
        match at.and_then(|seconds| DateTime::from_timestamp(seconds, 0)) {
            Some(timestamp) => {
                let day = hour_of(timestamp.fixed_offset(), offset)
                    .chars()
                    .take(10)
                    .collect::<String>();
                let total = self.safety_check_days.entry(day).or_default();
                *total = total.saturating_add(count);
            }
            None => {
                self.undated_safety_checks = self.undated_safety_checks.saturating_add(count);
            }
        }
    }

    fn total_safety_checks(&self) -> u64 {
        self.safety_check_days
            .values()
            .copied()
            .fold(self.undated_safety_checks, u64::saturating_add)
    }

    /// `reasoning`, `cache_writes`: whether the source counts thinking, and
    /// what was written to the cache, apart.
    fn stats(self, agent: AgentKind, reasoning: bool, cache_writes: bool) -> AgentUsageStats {
        let notes = if agent == AgentKind::Antigravity {
            antigravity_notes(self.total_safety_checks(), false)
        } else {
            Vec::new()
        };
        let counts = |parts: Parts| UsageCounts {
            tokens: parts.tokens(),
            input: Some(parts.input),
            cached: Some(parts.cached),
            cache_writes: cache_writes.then_some(parts.cache_writes),
            output: Some(parts.output),
            reasoning: reasoning.then_some(parts.reasoning),
        };
        let mut models = self
            .models
            .into_iter()
            .map(|(model, parts)| UsageByModel {
                model,
                counts: counts(parts),
            })
            .collect::<Vec<_>>();
        models.sort_by(|a, b| {
            b.counts
                .tokens
                .cmp(&a.counts.tokens)
                .then_with(|| a.model.cmp(&b.model))
        });
        AgentUsageStats {
            agent,
            source: UsageSource::Records,
            unavailable: None,
            days: self
                .days
                .into_iter()
                .map(|(date, tokens)| UsageDay { date, tokens })
                .collect(),
            totals: counts(self.totals),
            models,
            models_from: None,
            hours: self
                .hours
                .into_iter()
                .filter_map(|(at, tokens)| {
                    Some(UsageHour {
                        date: at.get(..10)?.to_owned(),
                        hour: at.get(11..13)?.parse().ok()?,
                        tokens,
                    })
                })
                .collect(),
            hours_from: None,
            day_models: self
                .day_models
                .into_iter()
                .map(|((date, model), parts)| UsageDayModel {
                    date,
                    model,
                    counts: counts(parts),
                })
                .collect(),
            sessions: Some(self.sessions.len() as u64),
            session_days: self
                .session_days
                .into_iter()
                .map(|(date, places)| UsageSessionDay {
                    date,
                    sessions: places.into_iter().collect(),
                })
                .collect(),
            longest_turn_seconds: None,
            unreadable: (self.unreadable > 0).then_some(self.unreadable),
            notes,
            ledger: None,
        }
    }

    /// Another root's records added to these.
    fn merge(&mut self, other: Tally) {
        for (day, tokens) in other.days {
            let sum = self.days.entry(day).or_default();
            *sum = sum.saturating_add(tokens);
        }
        for (hour, tokens) in other.hours {
            let sum = self.hours.entry(hour).or_default();
            *sum = sum.saturating_add(tokens);
        }
        for (key, parts) in other.day_models {
            self.day_models.entry(key).or_default().add(parts);
        }
        self.totals.add(other.totals);
        for (model, parts) in other.models {
            self.models.entry(model).or_default().add(parts);
        }
        // The other's conversations by name, at their places here.
        let names = other
            .sessions
            .into_iter()
            .map(|(name, place)| (place, name))
            .collect::<HashMap<_, _>>();
        for (day, places) in other.session_days {
            for place in places {
                if let Some(name) = names.get(&place) {
                    self.session(name, &day);
                }
            }
        }
        for (day, checks) in other.safety_check_days {
            let sum = self.safety_check_days.entry(day).or_default();
            *sum = sum.saturating_add(checks);
        }
        self.undated_safety_checks = self
            .undated_safety_checks
            .saturating_add(other.undated_safety_checks);
        self.unreadable += other.unreadable;
    }
}

fn antigravity_notes(safety_checks: u64, today: bool) -> Vec<String> {
    let noun = if safety_checks == 1 {
        "check"
    } else {
        "checks"
    };
    if today {
        if safety_checks > 0 {
            vec![format!(
                "Observed {safety_checks} Auto safety-model command {noun} today (PolicyGuardian) outside the sandbox. Antigravity runs this extra server-side safety model without recording its tokens in local conversation logs, so those calls are not mixed into today's model totals."
            )]
        } else {
            vec![
                "Auto safety-model checks (when a command leaves the terminal sandbox under Auto mode) run on an extra server-side model omitted from local Antigravity token records."
                    .to_owned(),
            ]
        }
    } else if safety_checks > 0 {
        vec![format!(
            "Observed {safety_checks} Auto safety-model command {noun} (PolicyGuardian) outside the sandbox. Antigravity runs this extra server-side safety model without recording its tokens in local conversation logs, so those calls are not mixed into the model totals."
        )]
    } else {
        vec![
            "Auto safety-model checks (when a command leaves the terminal sandbox under Auto mode) run on an extra server-side model whose tokens are omitted from local Antigravity conversation records."
                .to_owned(),
        ]
    }
}

/// JSON object keys cannot be a pair; keep the sorted map as pairs on disk.
mod model_days {
    use super::*;
    pub(super) fn serialize<S: serde::Serializer>(
        map: &BTreeMap<(String, String), Parts>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        map.iter().collect::<Vec<_>>().serialize(serializer)
    }
    pub(super) fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<(String, String), Parts>, D::Error> {
        Ok(Vec::<((String, String), Parts)>::deserialize(deserializer)?
            .into_iter()
            .collect())
    }
}

/// The reader's hour of `at`, `YYYY-MM-DDTHH`: its first ten characters
/// are the reader's day.
fn hour_of(at: DateTime<FixedOffset>, offset: FixedOffset) -> String {
    at.with_timezone(&offset).format("%Y-%m-%dT%H").to_string()
}

/// An RFC 3339 time, in seconds since the epoch.
fn seconds(at: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(at)
        .ok()
        .map(|at| at.timestamp())
}

fn millis(at: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(at)
        .ok()
        .map(|at| at.timestamp_millis())
}

/// Files named `name` (or ending in `.jsonl` when `name` is empty) under
/// `root`, without following links, sorted, and how many directories or
/// files there could not be read.
fn record_files(root: &Path, name: &str) -> (Vec<PathBuf>, u64) {
    let mut found = Vec::new();
    let mut unreadable = 0u64;
    let mut pending = vec![(root.to_path_buf(), 0)];
    while let Some((directory, depth)) = pending.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            unreadable += 1;
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() && depth < MAX_DEPTH {
                pending.push((path, depth + 1));
            } else if kind.is_file()
                && (if name.is_empty() {
                    path.extension()
                        .is_some_and(|extension| extension == "jsonl")
                } else {
                    entry.file_name() == name
                })
            {
                if entry
                    .metadata()
                    .is_ok_and(|metadata| metadata.len() <= MAX_FILE_BYTES)
                {
                    found.push(path);
                } else {
                    unreadable += 1;
                }
            }
        }
    }
    found.sort();
    #[cfg(test)]
    found.retain(|path| cache_tests::included(path));
    (found, unreadable)
}

/// Whether a line is JSON at all: one of another shape is not a record of
/// usage, but a line that is not JSON is a record that could not be read.
fn is_json(line: &str) -> bool {
    serde_json::from_str::<serde::de::IgnoredAny>(line).is_ok()
}

fn claude_projects() -> Option<PathBuf> {
    crate::native_history::claude::projects_dir()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeEntry {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    session_id: Option<String>,
    request_id: Option<String>,
    message: Option<ClaudeMessage>,
}

#[derive(Deserialize)]
struct ClaudeMessage {
    id: Option<String>,
    model: Option<String>,
    usage: Option<ClaudeUsage>,
}

#[derive(Deserialize)]
struct ClaudeUsage {
    input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    output_tokens: Option<u64>,
}

/// A Claude Code transcript as kept: its responses' calls, and the last
/// one's key, since a response written over several lines repeats its usage
/// on each.
#[derive(Clone, Default, Serialize, Deserialize)]
struct ClaudeFile {
    calls: Calls,
    last: Option<u64>,
}

static CLAUDE_FILES: LineFiles<ClaudeFile> = LineFiles::new("claude-ms");

/// Claude Code's transcripts, subagents' included. A response counts once.
fn claude(root: &Path, offset: FixedOffset, scan: &mut Scan) -> Result<Tally, UsageGap> {
    records_root(root)?;
    let mut tally = Tally::default();
    let (files, unreadable) = record_files(root, "");
    tally.unreadable += unreadable;
    CLAUDE_FILES.keep_only(root, &files);
    for path in files {
        let file = CLAUDE_FILES.read(&path, &["\"usage\""], claude_line);
        tally.unreadable += file.unreadable;
        let changed = scan.file(
            root,
            &path,
            FileUsage {
                incomplete: file.incomplete,
                ..FileUsage::new(&file.kept.calls)
            },
            &mut tally,
            offset,
        );
        CLAUDE_FILES.save(&path, &file, changed);
    }
    Ok(tally)
}

/// One transcript line: a response's call, when it is one.
fn claude_line(file: &mut ClaudeFile, line: &str) -> bool {
    let Ok(entry) = serde_json::from_str::<ClaudeEntry>(line) else {
        return is_json(line);
    };
    if entry.kind.as_deref() != Some("assistant") {
        return true;
    }
    let Some(message) = entry.message else {
        return true;
    };
    let (Some(usage), Some(model)) = (message.usage, message.model) else {
        return true;
    };
    // Claude Code's own notices, not a model's.
    if model == "<synthetic>" {
        return true;
    }
    let id = (message.id.is_some() || entry.request_id.is_some())
        .then(|| key((&message.id, &entry.request_id)));
    if id.is_some() && id == file.last {
        return true;
    }
    file.last = id;
    let cached = usage.cache_read_input_tokens.unwrap_or_default();
    let writes = usage.cache_creation_input_tokens.unwrap_or_default();
    let parts = Parts {
        input: usage
            .input_tokens
            .unwrap_or_default()
            .saturating_add(writes)
            .saturating_add(cached),
        cached,
        cache_writes: writes,
        output: usage.output_tokens.unwrap_or_default(),
        reasoning: 0,
    };
    let at = entry.timestamp.as_deref().and_then(millis);
    file.calls
        .push_millis(id, at, &model, entry.session_id.as_deref(), parts);
    true
}

/// Where a Grok Build home keeps its conversations: 1.x's `sessions`, and
/// 2.x's. 2.x has `agent-host/sessions`, and a `daemon/run/<profile>/sessions`
/// for the strict and minimal sandboxes (2.0.6). Each is called
/// `sessions`, which is what the ledger takes for a root.
fn grok_roots(home: &Path) -> Vec<PathBuf> {
    let mut profiles: Vec<PathBuf> = fs::read_dir(home.join("daemon").join("run"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|profile| profile.path().join("sessions"))
        .filter(|sessions| sessions.is_dir())
        .collect();
    profiles.sort();
    let mut roots = vec![
        home.join("sessions"),
        home.join("agent-host").join("sessions"),
    ];
    roots.append(&mut profiles);
    roots
}

/// Whether a `usage.json` is 2.x's: a conversation's folder is directly under
/// `sessions` there, and under its workspace's in 1.x.
fn grok_unified(path: &Path) -> bool {
    path.parent()
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .is_some_and(|name| name == "sessions")
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct GrokUsageFile {
    session_id: Option<String>,
    updated_at: Option<String>,
    session: Option<GrokUsage>,
    turns: Vec<GrokUsage>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct GrokUsage {
    ended_at: Option<String>,
    primary_model_id: Option<String>,
    model_usage: BTreeMap<String, GrokUsage>,
    input_tokens: u64,
    output_tokens: u64,
    cached_read_tokens: u64,
    reasoning_tokens: u64,
}

impl GrokUsage {
    /// Grok's input includes cached reads and its output includes thinking.
    fn parts(&self) -> Parts {
        Parts {
            input: self.input_tokens,
            cached: self.cached_read_tokens,
            cache_writes: 0,
            output: self.output_tokens,
            reasoning: self.reasoning_tokens,
        }
    }

    fn add_to(&self, calls: &mut Calls, at: i64, session: &str, turn: Option<u64>) {
        if self.model_usage.is_empty() {
            let model = self.primary_model_id.as_deref().unwrap_or("grok");
            calls.push_millis(
                turn.map(|turn| key((turn, model))),
                Some(at),
                model,
                Some(session),
                self.parts(),
            );
        } else {
            for (model, usage) in &self.model_usage {
                calls.push_millis(
                    turn.map(|turn| key((turn, model))),
                    Some(at),
                    model,
                    Some(session),
                    usage.parts(),
                );
            }
        }
    }
}

/// A Grok Build `usage.json` as kept: its calls, and its session's key.
#[derive(Serialize, Deserialize)]
struct GrokFile {
    cumulative: bool,
    unsplit: bool,
    session: Option<u64>,
    calls: Calls,
}

static GROK_FILES: WholeFiles<GrokFile> = WholeFiles::new("grok-ms");

/// Grok Build's `usage.json` beside each session, turn by turn.
fn grok(root: &Path, offset: FixedOffset, scan: &mut Scan) -> Result<Tally, UsageGap> {
    records_root(root)?;
    let mut tally = Tally::default();
    let (files, unreadable) = record_files(root, "usage.json");
    tally.unreadable += unreadable;
    GROK_FILES.keep_only(root, &files);
    for path in files {
        let Some(file) = GROK_FILES.read(&path, &[], || grok_file(&path)) else {
            tally.unreadable += 1;
            continue;
        };
        let usage = FileUsage {
            group: file.session,
            cumulative: file.cumulative,
            unsplit: file.unsplit,
            ..FileUsage::new(&file.calls)
        };
        if scan.file(root, &path, usage, &mut tally, offset) {
            GROK_FILES.save(&path, &file);
        }
    }
    Ok(tally)
}

fn grok_file(path: &Path) -> Option<GrokFile> {
    let file = fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<GrokUsageFile>(&bytes).ok())?;
    let session = file
        .session_id
        .clone()
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let mut calls = Calls::default();
    if file.turns.is_empty() {
        // Only the session's sum: it counts on the day it last changed.
        if let (Some(sum), Some(at)) = (&file.session, file.updated_at.as_deref().and_then(millis))
        {
            sum.add_to(&mut calls, at, &session, None);
        }
    }
    let mut repeats = HashMap::<i64, u32>::new();
    for turn in &file.turns {
        if let Some(at) = turn.ended_at.as_deref().and_then(millis) {
            let repeat = repeats.entry(at).or_default();
            *repeat += 1;
            let identity = file
                .session_id
                .as_ref()
                .map(|id| key(("grok-turn", id, at, *repeat)));
            turn.add_to(&mut calls, at, &session, identity);
        }
    }
    Some(GrokFile {
        cumulative: file.turns.is_empty(),
        unsplit: file.turns.is_empty()
            && file
                .session
                .as_ref()
                .is_some_and(|sum| sum.model_usage.is_empty()),
        // One file counts for a session. A conversation carried from 1.x has
        // one in each, and 2.x's holds only the turns made there (2.0.6), so
        // the two are apart. A turn in both would still count once, by its key.
        session: file.session_id.as_deref().map(|id| {
            if grok_unified(path) {
                key(("grok-2x", id))
            } else {
                key(id)
            }
        }),
        calls,
    })
}

fn muse_sessions() -> Option<PathBuf> {
    crate::muse_catalog::data_home().map(|home| home.join("muse/sessions"))
}

#[derive(Deserialize)]
struct MuseRecord {
    id: Option<String>,
    recorded_at: Option<i64>,
    payload: Option<MusePayload>,
}

#[derive(Deserialize)]
struct MusePayload {
    event: Option<MuseEvent>,
}

#[derive(Deserialize)]
struct MuseEvent {
    kind: Option<String>,
    model: Option<String>,
    usage: Option<MuseUsage>,
    /// A `status` event's: the stream a model call opened, and the model
    /// its provider was asked for.
    details: Option<MuseStatus>,
}

#[derive(Deserialize)]
struct MuseStatus {
    phase: Option<String>,
    #[serde(default)]
    facets: Vec<MuseFacet>,
}

#[derive(Deserialize)]
struct MuseFacet {
    detail: Option<MuseFacetDetail>,
}

#[derive(Deserialize)]
struct MuseFacetDetail {
    kind: Option<String>,
    model: Option<String>,
}

/// The model a call's usage counts under. Muse 1.4.6's contributor mode runs a model's hidden `-contributor` twin while the call's
/// `model_completed` still names the model chosen; the twin is in the
/// provider's own `status` just before it. Measured 2026-10-13: a
/// `muse-spark-1.2` session with the mode on completed as `muse-spark-1.2`
/// after its provider stream named `muse-spark-1.2-contributor`.
fn muse_counted_model(completed: Option<&str>, provider: Option<String>) -> String {
    match (completed, provider) {
        (Some(model), Some(provider)) if provider == format!("{model}-contributor") => provider,
        (Some(model), _) => model.to_owned(),
        (None, Some(provider)) => provider,
        (None, None) => "muse".to_owned(),
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct MuseUsage {
    input_tokens: u64,
    cached_tokens: u64,
    output_tokens: u64,
    reasoning_tokens: u64,
}

/// A Muse Code `session.jsonl` as kept: its calls, and the provider's model
/// for the call whose stream opened last.
#[derive(Clone, Default, Serialize, Deserialize)]
struct MuseFile {
    calls: Calls,
    provider: Option<String>,
}

static MUSE_FILES: LineFiles<MuseFile> = LineFiles::new("muse-ms");

/// Muse Code's `session.jsonl` streams, subagents' included: each model
/// call's `model_completed`. Muse counts thinking apart from the output, as
/// its usage report adds them.
fn muse(root: &Path, offset: FixedOffset, scan: &mut Scan) -> Result<Tally, UsageGap> {
    records_root(root)?;
    let mut tally = Tally::default();
    let (files, unreadable) = record_files(root, "session.jsonl");
    tally.unreadable += unreadable;
    MUSE_FILES.keep_only(root, &files);
    for path in files {
        // A subagent's stream counts toward its parent's conversation.
        let is_subagent = path
            .components()
            .any(|component| component.as_os_str() == "subagent");
        let session = path
            .parent()
            .filter(|_| !is_subagent)
            .map(|session| session.to_string_lossy().into_owned());
        let markers = ["\"model_completed\"", "\"stream_succeeded\""];
        let file = MUSE_FILES.read(&path, &markers, |file, line| {
            muse_line(file, line, session.as_deref())
        });
        tally.unreadable += file.unreadable;
        let changed = scan.file(
            root,
            &path,
            FileUsage {
                incomplete: file.incomplete,
                ..FileUsage::new(&file.kept.calls)
            },
            &mut tally,
            offset,
        );
        MUSE_FILES.save(&path, &file, changed);
    }
    Ok(tally)
}

/// One stream line: a call's usage, or the model its provider named.
fn muse_line(file: &mut MuseFile, line: &str, session: Option<&str>) -> bool {
    let Ok(record) = serde_json::from_str::<MuseRecord>(line) else {
        return is_json(line);
    };
    let Some(event) = record.payload.and_then(|payload| payload.event) else {
        return true;
    };
    if let Some(status) = &event.details
        && status.phase.as_deref() == Some("stream_succeeded")
    {
        file.provider = status
            .facets
            .iter()
            .filter_map(|facet| facet.detail.as_ref())
            .find(|detail| detail.kind.as_deref() == Some("provider"))
            .and_then(|detail| detail.model.clone());
        return true;
    }
    if event.kind.as_deref() != Some("model_completed") {
        return true;
    }
    let model = muse_counted_model(event.model.as_deref(), file.provider.take());
    // A call without its usage or its time is unreadable.
    let at = record
        .recorded_at
        .filter(|_| event.usage.is_some())
        .and_then(DateTime::from_timestamp_micros)
        .map(|at| at.timestamp_millis());
    let usage = event.usage.unwrap_or_default();
    let parts = Parts {
        input: usage.input_tokens,
        cached: usage.cached_tokens,
        cache_writes: 0,
        output: usage.output_tokens.saturating_add(usage.reasoning_tokens),
        reasoning: usage.reasoning_tokens,
    };
    file.calls
        .push_millis(record.id.as_deref().map(key), at, &model, session, parts);
    true
}

/// Codex's own home: `CODEX_HOME`, else `~/.codex`.
fn codex_sessions() -> Option<PathBuf> {
    codex_sessions_from(|key| std::env::var_os(key))
}

fn codex_sessions_from(get: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    get("CODEX_HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
        .or_else(|| {
            ["HOME", "USERPROFILE"]
                .into_iter()
                .filter_map(get)
                .map(PathBuf::from)
                .find(|home| home.is_absolute())
                .map(|home| home.join(".codex"))
        })
        .map(|home| home.join("sessions"))
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CodexRecord {
    timestamp: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    payload: Option<CodexPayload>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CodexPayload {
    #[serde(rename = "type")]
    kind: Option<String>,
    turn_id: Option<String>,
    model: Option<String>,
    response_id: Option<String>,
    usage: Option<CodexUsage>,
    info: Option<CodexInfo>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CodexInfo {
    total_token_usage: Option<CodexUsage>,
}

/// Codex's counts: its input includes what the cache supplied and its output
/// includes the reasoning.
#[derive(Clone, Copy, Default, Deserialize)]
#[serde(default)]
struct CodexUsage {
    input_tokens: Option<u64>,
    cached_input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    reasoning_output_tokens: Option<u64>,
}

impl CodexUsage {
    fn parts(self) -> Parts {
        Parts {
            input: self.input_tokens.unwrap_or_default(),
            cached: self.cached_input_tokens.unwrap_or_default(),
            cache_writes: 0,
            output: self.output_tokens.unwrap_or_default(),
            reasoning: self.reasoning_output_tokens.unwrap_or_default(),
        }
    }
}

/// A Codex session record as kept: its response records' calls; its running
/// totals' growth, counted only for a file from before those records; and
/// what it carries from line to line -- each turn's model, the model last
/// named, the last total, and whether a turn has begun.
#[derive(Clone, Default, Serialize, Deserialize)]
struct CodexFile {
    calls: Calls,
    /// Whether it has response records at all.
    answered: bool,
    growth: Vec<Call>,
    turns: HashMap<String, String>,
    model: Option<String>,
    last: Parts,
    turned: bool,
}

static CODEX_FILES: LineFiles<CodexFile> = LineFiles::new("codex");

/// Codex's session records (`sessions/**/rollout-*.jsonl`): each response's
/// `token_usage_record`, counted once by its response id, under the model its
/// turn's `turn_context` names. A file from before those records has only its
/// running `token_count` totals, whose growth is counted instead; a total
/// before the file's first turn is carried over from the conversation it was
/// forked from, which counted it.
fn codex_local(root: &Path, offset: FixedOffset, scan: &mut Scan) -> Result<Tally, UsageGap> {
    let seen = &mut scan.seen;
    records_root(root)?;
    let mut tally = Tally::default();
    let (files, unreadable) = record_files(root, "");
    tally.unreadable += unreadable;
    CODEX_FILES.keep_only(root, &files);
    let markers = [
        "\"turn_context\"",
        "\"token_usage_record\"",
        "\"token_count\"",
    ];
    for path in files {
        let session = path.to_string_lossy().into_owned();
        let file = CODEX_FILES.read(&path, &markers, |file, line| {
            codex_line(file, line, &session)
        });
        tally.unreadable += file.unreadable;
        let kept = &file.kept;
        // Response records count once each, a copy's too; a file without
        // them, once by its name.
        let changed = if kept.answered {
            tally.count_cached(&kept.calls.calls, &kept.calls, seen, offset, false)
        } else if path
            .file_name()
            .is_some_and(|name| seen.first(key(name.to_string_lossy())))
        {
            tally.count_cached(&kept.growth, &kept.calls, seen, offset, true)
        } else {
            false
        };
        CODEX_FILES.save(&path, &file, changed);
    }
    Ok(tally)
}

/// One session record line.
fn codex_line(file: &mut CodexFile, line: &str, session: &str) -> bool {
    let Ok(record) = serde_json::from_str::<CodexRecord>(line) else {
        return is_json(line);
    };
    let Some(payload) = record.payload else {
        return true;
    };
    let at = record.timestamp.as_deref().and_then(seconds);
    match (record.kind.as_deref(), payload.kind.as_deref()) {
        (Some("turn_context"), _) => {
            file.turned = true;
            if let Some(named) = payload.model {
                if let Some(turn) = payload.turn_id {
                    file.turns.insert(turn, named.clone());
                }
                file.model = Some(named);
            }
        }
        (Some("token_usage_record"), _) => {
            let (Some(at), Some(usage)) = (at, payload.usage) else {
                return false;
            };
            file.answered = true;
            let named = payload
                .turn_id
                .as_ref()
                .and_then(|turn| file.turns.get(turn).cloned())
                .or_else(|| file.model.clone());
            file.calls.push(
                payload.response_id.as_deref().map(key),
                Some(at),
                named.as_deref().unwrap_or("unknown"),
                Some(session),
                usage.parts(),
            );
        }
        (Some("event_msg"), Some("token_count")) => {
            let Some(total) = payload.info.and_then(|info| info.total_token_usage) else {
                return true;
            };
            let Some(at) = at else {
                return false;
            };
            let total = total.parts();
            if !file.turned {
                file.last = total;
                return true;
            }
            let last = file.last;
            // A total lower than the last is a new count, not a negative
            // one.
            let grew = if total.input < last.input || total.output < last.output {
                total
            } else {
                Parts {
                    input: total.input - last.input,
                    cached: total.cached.saturating_sub(last.cached),
                    cache_writes: 0,
                    output: total.output - last.output,
                    reasoning: total.reasoning.saturating_sub(last.reasoning),
                }
            };
            file.last = total;
            let call = file.calls.call(
                None,
                Some(at),
                file.model.as_deref().unwrap_or("unknown"),
                Some(session),
                grew,
            );
            file.growth.push(call);
        }
        _ => {}
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn east(hours: i32) -> FixedOffset {
        FixedOffset::east_opt(hours * 3600).unwrap()
    }

    fn write(root: &Path, relative: &str, lines: &[Value]) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text = lines
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(path, text + "\n").unwrap();
    }

    fn days(tally: &Tally) -> Vec<(&str, u64)> {
        tally
            .days
            .iter()
            .map(|(day, tokens)| (day.as_str(), *tokens))
            .collect()
    }

    fn claude_line(id: &str, request: &str, at: &str, model: &str, output: u64) -> Value {
        json!({
            "type": "assistant", "sessionId": "s1", "requestId": request, "timestamp": at,
            "message": {"id": id, "model": model, "role": "assistant", "content": [],
                "usage": {"input_tokens": 10, "cache_creation_input_tokens": 100,
                    "cache_read_input_tokens": 1000, "output_tokens": output}}
        })
    }

    #[test]
    fn claude_counts_each_response_once_on_the_readers_day() {
        let root = tempfile::tempdir().unwrap();
        let one = claude_line(
            "m1",
            "r1",
            "2026-09-29T20:00:00.000Z",
            "claude-sonnet-5-5",
            5,
        );
        write(
            root.path(),
            "proj/s1.jsonl",
            &[
                json!({"type": "user", "sessionId": "s1", "message": {"role": "user", "content": "hi"}}),
                // A response over two lines, with its usage on each.
                one.clone(),
                one,
                claude_line(
                    "m2",
                    "r2",
                    "2026-09-29T08:00:00.000Z",
                    "claude-haiku-4-5",
                    1,
                ),
                claude_line("m3", "r3", "2026-09-29T08:00:00.000Z", "<synthetic>", 0),
            ],
        );
        // A subagent's transcript, under its conversation's directory.
        let mut child = claude_line(
            "m4",
            "r4",
            "2026-09-30T01:00:00.000Z",
            "claude-haiku-4-5",
            4,
        );
        child["isSidechain"] = json!(true);
        write(root.path(), "proj/s1/subagents/agent-a.jsonl", &[child]);

        let tally = claude(root.path(), east(8), &mut Scan::default()).unwrap();
        // 20:00 UTC on the 29th is the 30th at UTC+8.
        assert_eq!(
            days(&tally),
            [("2026-09-29", 1111), ("2026-09-30", 1115 + 1114)]
        );
        assert_eq!(
            tally.totals,
            Parts {
                input: 3330,
                cached: 3000,
                cache_writes: 300,
                output: 10,
                reasoning: 0
            }
        );
        assert_eq!(tally.models["claude-haiku-4-5"].tokens(), 1111 + 1114);
        assert_eq!(tally.sessions.len(), 1);

        let stats = tally.stats(AgentKind::Claude, false, true);
        assert_eq!(stats.models[0].model, "claude-haiku-4-5");
        assert_eq!(stats.totals.tokens, 3340);
        assert_eq!(stats.totals.reasoning, None);
        assert_eq!(stats.totals.cache_writes, Some(300));
        assert_eq!(stats.days.len(), 2);
        // The one conversation, on both its days.
        assert_eq!(
            stats.session_days,
            [
                UsageSessionDay {
                    date: "2026-09-29".into(),
                    sessions: vec![0]
                },
                UsageSessionDay {
                    date: "2026-09-30".into(),
                    sessions: vec![0]
                }
            ]
        );
    }

    #[test]
    fn a_transcript_read_before_is_read_on_from_where_it_stopped() {
        use std::io::Write;
        let root = tempfile::tempdir().unwrap();
        let at = "2026-09-29T08:00:00.000Z";
        let first = claude_line("m1", "r1", at, "claude-haiku-4-5", 1);
        write(root.path(), "proj/s1.jsonl", std::slice::from_ref(&first));
        let read = || claude(root.path(), east(0), &mut Scan::default()).unwrap();
        assert_eq!(read().totals.tokens(), 1111);
        assert_eq!(read().totals.tokens(), 1111);
        // The response's own line again, and a new one: the new one counts.
        let mut more = fs::OpenOptions::new()
            .append(true)
            .open(root.path().join("proj/s1.jsonl"))
            .unwrap();
        let second = claude_line(
            "m2",
            "r2",
            "2026-09-30T08:00:00.000Z",
            "claude-haiku-4-5",
            2,
        );
        writeln!(more, "{first}\n{second}").unwrap();
        let tally = read();
        assert_eq!(tally.totals.tokens(), 1111 + 1112);
        assert_eq!(days(&tally), [("2026-09-29", 1111), ("2026-09-30", 1112)]);
        // A copy elsewhere still counts once.
        write(root.path(), "copy/s1.jsonl", &[first, second]);
        assert_eq!(read().totals.tokens(), 1111 + 1112);
    }

    #[test]
    fn grok_counts_turns_on_the_day_they_ended() {
        let root = tempfile::tempdir().unwrap();
        let usage = |input: u64, output: u64| {
            json!({
                "inputTokens": input, "outputTokens": output, "cachedReadTokens": input / 2,
                "reasoningTokens": 1, "totalTokens": input + output
            })
        };
        let path = root.path().join("%2Fhome%2Fa/s1/usage.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            json!({
                "sessionId": "s1",
                "session": usage(300, 30),
                "turns": [
                    {"endedAt": "2026-09-28T10:00:00+00:00", "modelUsage": {"grok-4.6": usage(100, 10)}},
                    {"endedAt": "2026-09-29T10:00:00+00:00", "modelUsage": {
                        "grok-4.6": usage(100, 10), "grok-code-fast": usage(100, 10)}},
                ]
            })
            .to_string(),
        )
        .unwrap();
        let tally = grok(root.path(), east(0), &mut Scan::default()).unwrap();
        assert_eq!(days(&tally), [("2026-09-28", 110), ("2026-09-29", 220)]);
        assert_eq!(
            tally.totals,
            Parts {
                input: 300,
                cached: 150,
                cache_writes: 0,
                output: 30,
                reasoning: 3
            }
        );
        assert_eq!(tally.models["grok-4.6"].tokens(), 220);
        assert_eq!(tally.sessions.len(), 1);
    }

    /// A conversation made on 1.x and continued on 2.x has a record in each,
    /// as 1.0.97 and 2.0.6 wrote them: both count, a turn they share counts
    /// once, and the sandboxes' conversations count too.
    #[test]
    fn grok_2x_records_count_beside_1x_ones() {
        let home = tempfile::tempdir().unwrap();
        let write = |path: &str, id: &str, turns: &[(&str, u64)]| {
            let path = home.path().join(path).join("usage.json");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let turns: Vec<_> = turns
                .iter()
                .map(|(at, input)| {
                    json!({"endedAt": at, "primaryModelId": "grok-4.7", "inputTokens": input})
                })
                .collect();
            fs::write(&path, json!({"sessionId": id, "turns": turns}).to_string()).unwrap();
        };
        write(
            "sessions/%2Fhome%2Fa/carried",
            "carried",
            &[("2026-12-01T10:00:00Z", 100), ("2026-12-01T11:00:00Z", 10)],
        );
        let read = || {
            across(&grok_roots(home.path()), east(0), grok)
                .unwrap()
                .totals
                .tokens()
        };
        assert_eq!(read(), 110);
        write(
            "agent-host/sessions/carried",
            "carried",
            &[("2026-12-02T10:00:00Z", 1_000)],
        );
        assert_eq!(read(), 1_110);
        write(
            "agent-host/sessions/carried",
            "carried",
            &[
                ("2026-12-01T11:00:00Z", 10),
                ("2026-12-02T10:00:00Z", 1_000),
            ],
        );
        assert_eq!(read(), 1_110);
        write(
            "agent-host/sessions/made-on-2x",
            "made-on-2x",
            &[("2026-12-02T11:00:00Z", 20_000)],
        );
        write(
            "daemon/run/strict/sessions/strict",
            "strict",
            &[("2026-12-02T12:00:00Z", 300_000)],
        );
        assert_eq!(read(), 321_110);
        assert!(
            grok_roots(home.path())
                .iter()
                .all(|root| root.file_name().is_some_and(|name| name == "sessions"))
        );
    }

    #[test]
    fn muse_counts_model_calls_with_their_subagents_and_thinking() {
        let root = tempfile::tempdir().unwrap();
        let completed = |at: i64, model: &str| {
            json!({
                "recorded_at": at, "stream": {"kind": "session"},
                "payload": {"kind": "run", "event": {"kind": "model_completed", "model": model,
                    "usage": {"input_tokens": 100, "cached_tokens": 60, "output_tokens": 10, "reasoning_tokens": 5}}}
            })
        };
        // 2026-09-29T20:00:00Z in microseconds.
        let evening = 1_790_712_000_000_000;
        write(
            root.path(),
            "2026/09/29/p1/session.jsonl",
            &[
                json!({"recorded_at": evening, "payload": {"event": {"kind": "model_started"}}}),
                completed(evening, "muse-spark-1.3"),
            ],
        );
        write(
            root.path(),
            "2026/09/29/p1/subagent/c1/session.jsonl",
            &[completed(evening, "muse-spark-1.3-mini")],
        );
        let tally = muse(root.path(), east(-5), &mut Scan::default()).unwrap();
        assert_eq!(days(&tally), [("2026-09-29", 230)]);
        assert_eq!(
            tally.totals,
            Parts {
                input: 200,
                cached: 120,
                cache_writes: 0,
                output: 30,
                reasoning: 10
            }
        );
        // The subagent's stream is part of its parent's conversation.
        assert_eq!(tally.sessions.len(), 1);
        assert_eq!(tally.models.len(), 2);
        // 20:00 UTC is 15:00 five hours west: the week's hour, and the
        // day's models for a month or a week.
        let stats = tally.stats(AgentKind::Muse, true, false);
        assert_eq!(stats.totals.cache_writes, None);
        assert_eq!(
            stats.hours,
            [UsageHour {
                date: "2026-09-29".into(),
                hour: 15,
                tokens: 230
            }]
        );
        let mut by_model: Vec<_> = stats
            .day_models
            .iter()
            .map(|row| (row.date.as_str(), row.model.as_str(), row.counts.tokens))
            .collect();
        by_model.sort();
        assert_eq!(
            by_model,
            [
                ("2026-09-29", "muse-spark-1.3", 115),
                ("2026-09-29", "muse-spark-1.3-mini", 115)
            ]
        );
    }

    /// Muse 1.4.6's contributor mode: the call completes under the model
    /// chosen, after its provider stream named the twin it ran.
    #[test]
    fn muse_counts_a_contributor_call_under_the_model_it_ran() {
        let root = tempfile::tempdir().unwrap();
        let evening: i64 = 1_790_712_000_000_000;
        let stream = |model: &str| {
            json!({
                "recorded_at": evening,
                "payload": {"event": {"kind": "status", "details": {"phase": "stream_succeeded", "facets": [
                    {"attempt": 1, "error_kind": "stream_succeeded", "kind": "external_attempt"},
                    {"detail": {"kind": "provider", "model": model, "provider": "meta"}, "kind": "producer"}
                ]}}}
            })
        };
        let completed = |model: &str| {
            json!({
                "recorded_at": evening,
                "payload": {"event": {"kind": "model_completed", "model": model,
                    "usage": {"input_tokens": 100, "cached_tokens": 0, "output_tokens": 10, "reasoning_tokens": 0}}}
            })
        };
        write(
            root.path(),
            "2026/10/13/p1/session.jsonl",
            &[
                stream("muse-wonder-1.0-contributor"),
                completed("muse-wonder-1.0"),
                // With the mode off, the model is itself.
                stream("muse-wonder-1.0"),
                completed("muse-wonder-1.0"),
                // A twin's id chosen outright completes under it already.
                stream("muse-spark-1.2-contributor"),
                completed("muse-spark-1.2-contributor"),
                // A stream that names some other model lends it nothing.
                stream("muse-spark-9"),
                completed("muse-spark-1.3"),
            ],
        );
        let tally = muse(root.path(), east(0), &mut Scan::default()).unwrap();
        let mut models: Vec<_> = tally
            .models
            .iter()
            .map(|(model, parts)| (model.as_str(), parts.tokens()))
            .collect();
        models.sort();
        assert_eq!(
            models,
            [
                ("muse-spark-1.2-contributor", 110),
                ("muse-spark-1.3", 110),
                ("muse-wonder-1.0", 110),
                ("muse-wonder-1.0-contributor", 110)
            ]
        );
    }

    #[test]
    fn codex_reports_its_account_days_and_lifetime() {
        let stats = codex_account(&json!({
            "summary": {"lifetimeTokens": 1500, "peakDailyTokens": 1000, "longestRunningTurnSec": 12366},
            "dailyUsageBuckets": [
                {"startDate": "2026-09-01", "tokens": 1000},
                {"startDate": "2026-09-03", "tokens": 0},
                {"startDate": "2026-09-05", "tokens": 500}
            ],
            "threadUsage": null
        }))
        .unwrap();
        assert_eq!(stats.source, UsageSource::Account);
        assert_eq!(stats.totals.tokens, 1500);
        assert_eq!(stats.totals.input, None);
        assert_eq!(stats.longest_turn_seconds, Some(12366));
        assert_eq!(
            stats.days,
            [
                UsageDay {
                    date: "2026-09-01".into(),
                    tokens: 1000
                },
                UsageDay {
                    date: "2026-09-05".into(),
                    tokens: 500
                },
            ]
        );
        // No account numbers is not zero usage.
        assert!(codex_account(&json!({"dailyUsageBuckets": null})).is_none());
        assert!(
            codex_account(&json!({"dailyUsageBuckets": [{"startDate": "yesterday", "tokens": 1}]}))
                .is_none()
        );
    }

    #[test]
    fn no_records_and_unreadable_records_are_said_not_counted_as_zero() {
        let root = tempfile::tempdir().unwrap();
        // Never used here.
        assert_eq!(
            claude(&root.path().join("nothing"), east(0), &mut Scan::default()).unwrap_err(),
            UsageGap::NoRecords
        );
        // A malformed line and an unreadable usage file are passed over and
        // said; a last line still being written is not one of them.
        let good = claude_line(
            "m1",
            "r1",
            "2026-09-29T08:00:00.000Z",
            "claude-haiku-4-5",
            1,
        );
        let file = root.path().join("claude/proj/s1.jsonl");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(
            &file,
            format!("{good}\n{{\"type\":\"assistant\",\"usage\": oops\n{{\"type\":\"user\",\"message\":\"usage\"}}\n{{\"type\":\"assistant\",\"usage\""),
        )
        .unwrap();
        let tally = claude(&root.path().join("claude"), east(0), &mut Scan::default()).unwrap();
        assert_eq!(tally.totals.tokens(), 1111);
        assert_eq!(tally.unreadable, 1);
        let stats = tally.stats(AgentKind::Claude, false, true);
        assert_eq!(stats.unreadable, Some(1));
        assert_eq!(stats.unavailable, None);
        let grok_root = root.path().join("grok/%2Fhome/s1");
        fs::create_dir_all(&grok_root).unwrap();
        fs::write(grok_root.join("usage.json"), b"{ not usage").unwrap();
        let tally = grok(&root.path().join("grok"), east(0), &mut Scan::default()).unwrap();
        assert_eq!((tally.totals.tokens(), tally.unreadable), (0, 1));
        // An empty store read without trouble is zero, and says nothing more.
        fs::create_dir_all(root.path().join("muse")).unwrap();
        let stats = muse(&root.path().join("muse"), east(0), &mut Scan::default())
            .unwrap()
            .stats(AgentKind::Muse, true, false);
        assert_eq!((stats.totals.tokens, stats.unreadable), (0, None));
    }

    fn codex_line(at: &str, kind: &str, payload: Value) -> Value {
        json!({"timestamp": at, "type": kind, "payload": payload})
    }

    fn codex_usage(input: u64, output: u64) -> Value {
        json!({"input_tokens": input, "cached_input_tokens": input / 2, "cache_write_input_tokens": 0,
            "output_tokens": output, "reasoning_output_tokens": output / 2, "total_tokens": input + output})
    }

    #[test]
    fn codex_records_split_its_usage_by_model() {
        let root = tempfile::tempdir().unwrap();
        let at = "2026-09-29T08:00:00.000Z";
        write(
            root.path(),
            "2026/09/29/rollout-a.jsonl",
            &[
                codex_line(
                    at,
                    "turn_context",
                    json!({"turn_id": "t1", "model": "gpt-a"}),
                ),
                codex_line(
                    at,
                    "token_usage_record",
                    json!({"turn_id": "t1", "response_id": "r1", "usage": codex_usage(100, 10)}),
                ),
                // Its running total, which the response records already say.
                codex_line(
                    at,
                    "event_msg",
                    json!({"type": "token_count", "info": {"total_token_usage": codex_usage(100, 10)}}),
                ),
                codex_line(
                    at,
                    "turn_context",
                    json!({"turn_id": "t2", "model": "gpt-b"}),
                ),
                codex_line(
                    "2026-09-30T08:00:00.000Z",
                    "token_usage_record",
                    json!({"turn_id": "t2", "response_id": "r2", "usage": codex_usage(200, 20)}),
                ),
            ],
        );
        // From before the response records: the totals' growth, and a total
        // carried over from the conversation it was forked from.
        let total = |input, output| {
            codex_line(
                at,
                "event_msg",
                json!({"type": "token_count", "info": {"total_token_usage": codex_usage(input, output)}}),
            )
        };
        write(
            root.path(),
            "2026/09/28/rollout-b.jsonl",
            &[
                total(5000, 500),
                codex_line(at, "turn_context", json!({"model": "gpt-old"})),
                total(5100, 510),
                total(5300, 530),
            ],
        );
        let tally = codex_local(root.path(), east(0), &mut Scan::default()).unwrap();
        assert_eq!(
            days(&tally),
            [("2026-09-29", 110 + 330), ("2026-09-30", 220)]
        );
        assert_eq!(tally.models["gpt-a"].tokens(), 110);
        assert_eq!(tally.models["gpt-b"].tokens(), 220);
        assert_eq!(
            tally.models["gpt-old"],
            Parts {
                input: 300,
                cached: 150,
                cache_writes: 0,
                output: 30,
                reasoning: 15
            }
        );
        assert_eq!(tally.sessions.len(), 2);
    }

    #[test]
    fn the_same_records_under_two_homes_count_once() {
        let wsl = tempfile::tempdir().unwrap();
        let windows = tempfile::tempdir().unwrap();
        let at = "2026-09-29T08:00:00.000Z";
        let shared = [claude_line("m1", "r1", at, "claude-haiku-4-5", 1)];
        write(wsl.path(), "proj/s1.jsonl", &shared);
        // A copy of the conversation, with one response only there.
        write(
            windows.path(),
            "ssh-proj/s1.jsonl",
            &[
                shared[0].clone(),
                claude_line("m2", "r2", at, "claude-haiku-4-5", 2),
            ],
        );
        let roots = [wsl.path().to_path_buf(), windows.path().to_path_buf()];
        let tally = across(&roots, east(0), claude).unwrap();
        assert_eq!(tally.totals.tokens(), 1111 + 1112);
        assert_eq!(tally.sessions.len(), 1);

        // With its running total, as Codex writes it: the copy's response
        // record was counted, and its total is not counted for it.
        let record = [
            codex_line(
                at,
                "token_usage_record",
                json!({"response_id": "r1", "usage": codex_usage(100, 10)}),
            ),
            codex_line(at, "turn_context", json!({"model": "gpt-a"})),
            codex_line(
                at,
                "event_msg",
                json!({"type": "token_count", "info": {"total_token_usage": codex_usage(100, 10)}}),
            ),
        ];
        write(wsl.path(), "codex/rollout-a.jsonl", &record);
        write(windows.path(), "codex/rollout-a.jsonl", &record);
        let roots = [wsl.path().join("codex"), windows.path().join("codex")];
        let tally = across(&roots, east(0), codex_local).unwrap();
        assert_eq!((tally.totals.tokens(), tally.sessions.len()), (110, 1));
        // The model a record does not name is said as unknown.
        assert!(tally.models.contains_key("unknown"));

        // A home without the Agent's records adds nothing and hides nothing.
        let roots = [wsl.path().join("codex"), windows.path().join("absent")];
        assert_eq!(
            across(&roots, east(0), codex_local)
                .unwrap()
                .totals
                .tokens(),
            110
        );
    }

    #[test]
    fn codex_keeps_its_account_numbers_with_the_models_its_records_name() {
        let root = tempfile::tempdir().unwrap();
        let at = "2026-09-29T08:00:00.000Z";
        write(
            root.path(),
            "rollout-a.jsonl",
            &[
                codex_line(
                    at,
                    "turn_context",
                    json!({"turn_id": "t1", "model": "gpt-a"}),
                ),
                codex_line(
                    at,
                    "token_usage_record",
                    json!({"turn_id": "t1", "response_id": "r1", "usage": codex_usage(100, 10)}),
                ),
            ],
        );
        let local = || codex_local(root.path(), east(0), &mut Scan::default());
        let account = codex_account(&json!({
            "dailyUsageBuckets": [{"startDate": "2026-09-29", "tokens": 5000}]
        }))
        .unwrap();
        let stats = with_local_models(account, local());
        assert_eq!(
            (stats.source, stats.totals.tokens),
            (UsageSource::Account, 5000)
        );
        assert_eq!(stats.models_from, Some(UsageSource::Records));
        assert_eq!(stats.models[0].model, "gpt-a");
        assert_eq!(stats.models[0].counts.reasoning, Some(5));
        // Without the account's numbers, the records are the numbers.
        let stats = with_local_models(
            unavailable(
                AgentKind::Codex,
                UsageSource::Account,
                UsageGap::NotReported,
            ),
            local(),
        );
        assert_eq!(
            (stats.source, stats.totals.tokens, stats.unavailable),
            (UsageSource::Records, 110, None)
        );
        // Without records, the account's answer stands as it was.
        let stats = with_local_models(
            unavailable(
                AgentKind::Codex,
                UsageSource::Account,
                UsageGap::NotReported,
            ),
            Err(UsageGap::NoRecords),
        );
        assert_eq!(stats.unavailable, Some(UsageGap::NotReported));
    }

    #[cfg(unix)]
    #[test]
    fn a_records_directory_it_cannot_open_is_unreadable() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let closed = root.path().join("closed");
        fs::create_dir(&closed).unwrap();
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
        let read = claude(&closed, east(0), &mut Scan::default());
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
        // Root reads everything; the refusal is only observable otherwise.
        if fs::read_dir("/root").is_err() {
            assert_eq!(read.unwrap_err(), UsageGap::Unreadable);
        }
    }

    #[cfg(windows)]
    #[test]
    fn an_exclusively_held_record_is_unreadable_rather_than_zero_usage() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = tempfile::tempdir().unwrap();
        write(
            root.path(),
            "proj/s1.jsonl",
            &[claude_line(
                "m1",
                "r1",
                "2026-11-15T00:00:00.000Z",
                "claude-haiku-4-5",
                5,
            )],
        );
        let path = root.path().join("proj/s1.jsonl");
        let before = fs::read(&path).unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        match claude(root.path(), east(0), &mut Scan::default()) {
            Err(gap) => assert_eq!(gap, UsageGap::Unreadable),
            Ok(tally) => assert!(
                tally.unreadable > 0,
                "a sharing denial must not appear as measured zero usage"
            ),
        }
        drop(held);
        assert_eq!(fs::read(&path).unwrap(), before);
        let tally = claude(root.path(), east(0), &mut Scan::default()).unwrap();
        assert_eq!(tally.unreadable, 0);
        assert!(tally.totals.tokens() > 0);
    }

    #[test]
    fn antigravity_usage_notes_explain_safety_checks_without_mixing_into_tokens() {
        let mut tally = Tally::default();
        let mut seen = Seen::default();
        tally.record_safety_check(101, Some(1_790_712_000), 2, &mut seen, east(0));
        tally.record_safety_check(101, Some(1_790_712_000), 2, &mut seen, east(0));
        let days = tally.safety_check_days.clone();
        let day = days.keys().next().unwrap().clone();
        assert_eq!(days.get(&day).copied(), Some(2));
        let stats = tally.stats(AgentKind::Antigravity, true, true);
        assert_eq!(stats.totals.tokens, 0);
        assert!(stats.notes.iter().any(|note| {
            note.contains("2 Auto safety-model command checks") && note.contains("PolicyGuardian")
        }));
        let today = today_response(
            ReadUsageStatsResponse {
                agents: vec![stats],
            },
            day,
            &days,
        );
        assert!(today.agents[0].notes.iter().any(|note| {
            note.contains("2 Auto safety-model command checks today")
                && note.contains("PolicyGuardian")
        }));

        let zero_stats = Tally::default().stats(AgentKind::Antigravity, true, true);
        assert!(
            zero_stats
                .notes
                .iter()
                .any(|note| note.contains("Auto safety-model checks"))
        );
        let claude_stats = Tally::default().stats(AgentKind::Claude, false, true);
        assert!(claude_stats.notes.is_empty());
    }
}
