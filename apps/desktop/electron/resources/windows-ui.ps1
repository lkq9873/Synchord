# Synchord's Windows helper: reads and operates other apps' windows through UI
# Automation for the synchord_windows tool, never with the mouse or keyboard.
# The desktop host starts it when a conversation first uses the tool and
# speaks JSON lines with it on standard input and output
# (electron/host/windowsHelper.ts); it ends when its input closes.
#
# Windows PowerShell 5.1 compiles the C# below when it starts. It calls UI
# Automation's COM interface (UIAutomationCore): .NET's own
# System.Windows.Automation sees Windows Forms controls as bare panes.
# Keep this file ASCII: Windows PowerShell reads a script without a byte order
# mark in the system's code page.
$ErrorActionPreference = "Stop"
Add-Type -ReferencedAssemblies System.Drawing, System.Web.Extensions -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Web.Script.Serialization;

namespace SynchordWindows
{
    // UI Automation's COM interfaces, each declared up to the last slot this
    // helper calls. A slot it never calls keeps its place as a `_` method.
    [ComImport, Guid("30cbe57d-d9d0-452a-ab13-7ac5ac4825ee"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IUIAutomation
    {
        int CompareElements(IUIAutomationElement first, IUIAutomationElement second);
        void _CompareRuntimeIds(); void _GetRootElement();
        IUIAutomationElement ElementFromHandle(IntPtr hwnd);
        void _ElementFromPoint(); void _GetFocusedElement(); void _GetRootElementBuildCache();
        void _ElementFromHandleBuildCache(); void _ElementFromPointBuildCache();
        void _GetFocusedElementBuildCache(); void _CreateTreeWalker();
        IUIAutomationTreeWalker GetControlViewWalker();
        void _GetContentViewWalker(); void _GetRawViewWalker(); void _GetRawViewCondition();
        void _GetControlViewCondition(); void _GetContentViewCondition();
        IUIAutomationCacheRequest CreateCacheRequest();
        void _CreateTrueCondition(); void _CreateFalseCondition();
        IUIAutomationCondition CreatePropertyCondition(int propertyId, [MarshalAs(UnmanagedType.Struct)] object value);
    }

    [ComImport, Guid("352ffba8-0973-437c-a61f-f64cafd81df9"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IUIAutomationCondition { }

    [ComImport, Guid("34723aff-0c9d-49d0-9896-7ab52df8cd8a"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IUIAutomation2
    {
        // IUIAutomation's 55 slots.
        void _0(); void _1(); void _2(); void _3(); void _4(); void _5(); void _6(); void _7(); void _8();
        void _9(); void _10(); void _11(); void _12(); void _13(); void _14(); void _15(); void _16();
        void _17(); void _18(); void _19(); void _20(); void _21(); void _22(); void _23(); void _24();
        void _25(); void _26(); void _27(); void _28(); void _29(); void _30(); void _31(); void _32();
        void _33(); void _34(); void _35(); void _36(); void _37(); void _38(); void _39(); void _40();
        void _41(); void _42(); void _43(); void _44(); void _45(); void _46(); void _47(); void _48();
        void _49(); void _50(); void _51(); void _52(); void _53(); void _54();
        int GetAutoSetFocus();
        void SetAutoSetFocus(int value);
        uint GetConnectionTimeout();
        void SetConnectionTimeout(uint value);
        uint GetTransactionTimeout();
        void SetTransactionTimeout(uint value);
    }

    [ComImport, Guid("d22108aa-8ac5-49a5-837b-37bbb3d7591e"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IUIAutomationElement
    {
        void _SetFocus(); void _GetRuntimeId();
        IUIAutomationElement FindFirst(int scope, IUIAutomationCondition condition);
        void _FindAll();
        void _FindFirstBuildCache(); void _FindAllBuildCache();
        IUIAutomationElement BuildUpdatedCache(IUIAutomationCacheRequest cacheRequest);
        [return: MarshalAs(UnmanagedType.Struct)] object GetCurrentPropertyValue(int propertyId);
        void _GetCurrentPropertyValueEx();
        [return: MarshalAs(UnmanagedType.Struct)] object GetCachedPropertyValue(int propertyId);
        void _GetCachedPropertyValueEx(); void _GetCurrentPatternAs(); void _GetCachedPatternAs();
        [return: MarshalAs(UnmanagedType.IUnknown)] object GetCurrentPattern(int patternId);
    }

    [ComImport, Guid("4042c624-389c-4afc-a630-9df854a541fc"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IUIAutomationTreeWalker
    {
        void _GetParentElement(); void _GetFirstChildElement(); void _GetLastChildElement();
        void _GetNextSiblingElement(); void _GetPreviousSiblingElement(); void _NormalizeElement();
        IUIAutomationElement GetParentElementBuildCache(IUIAutomationElement element, IUIAutomationCacheRequest cacheRequest);
        IUIAutomationElement GetFirstChildElementBuildCache(IUIAutomationElement element, IUIAutomationCacheRequest cacheRequest);
        void _GetLastChildElementBuildCache();
        IUIAutomationElement GetNextSiblingElementBuildCache(IUIAutomationElement element, IUIAutomationCacheRequest cacheRequest);
    }

    [ComImport, Guid("b32a92b5-bc25-4078-9c08-d7ee95c48e03"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IUIAutomationCacheRequest
    {
        void AddProperty(int propertyId);
    }

    [ComImport, Guid("fb377fbe-8ea6-46d5-9c73-6499642d3059"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IUIAutomationInvokePattern { void Invoke(); }

    [ComImport, Guid("a94cd8b1-0844-4cd6-9d2d-640537ab39e9"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IUIAutomationValuePattern { void SetValue([MarshalAs(UnmanagedType.BStr)] string value); }

    [ComImport, Guid("94cf8058-9b8d-4ab9-8bfd-4cd0a33c8c70"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IUIAutomationTogglePattern { void Toggle(); }

    [ComImport, Guid("a8efa66a-0fda-421a-9194-38021f3578ea"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IUIAutomationSelectionItemPattern { void Select(); }

    [ComImport, Guid("619be086-1f4e-4ee4-bafa-210128738730"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IUIAutomationExpandCollapsePattern { void Expand(); void Collapse(); }

    [ComImport, Guid("828055ad-355b-4435-86d5-3b51c14a9b1b"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IUIAutomationLegacyIAccessiblePattern { void _Select(); void DoDefaultAction(); }

    public sealed class Refusal : Exception
    {
        public readonly string Code;
        public Refusal(string code, string message) : base(message) { Code = code; }
    }

    public static class Helper
    {
        // Property ids (UIAutomationClient.h).
        const int ProcessId = 30002, ControlType = 30003, Name = 30005, HasKeyboardFocus = 30008,
            IsEnabled = 30010, AutomationId = 30011, IsPassword = 30019, IsOffscreen = 30022,
            CanExpand = 30028, CanInvoke = 30031, CanSelect = 30036, CanToggle = 30041,
            HasValue = 30043, Value = 30045, ValueIsReadOnly = 30046, ExpandState = 30070,
            IsSelected = 30079, ToggleState = 30086, HasLegacy = 30090, DefaultAction = 30100,
            NativeWindowHandle = 30020;
        static readonly int[] Cached = { ProcessId, ControlType, Name, HasKeyboardFocus, IsEnabled,
            AutomationId, IsPassword, IsOffscreen, CanExpand, CanInvoke, CanSelect, CanToggle, HasValue,
            Value, ValueIsReadOnly, ExpandState, IsSelected, ToggleState, HasLegacy, DefaultAction,
            NativeWindowHandle };
        const int InvokePattern = 10000, ValuePattern = 10002, ExpandCollapsePattern = 10005,
            SelectionItemPattern = 10010, TogglePattern = 10015, LegacyPattern = 10018;
        static readonly string[] ControlTypes = { "Button", "Calendar", "CheckBox", "ComboBox", "Edit",
            "Hyperlink", "Image", "ListItem", "List", "Menu", "MenuBar", "MenuItem", "ProgressBar",
            "RadioButton", "ScrollBar", "Slider", "Spinner", "StatusBar", "Tab", "TabItem", "Text",
            "ToolBar", "ToolTip", "Tree", "TreeItem", "Custom", "Group", "Thumb", "DataGrid", "DataItem",
            "Document", "SplitButton", "Window", "Pane", "Header", "HeaderItem", "Table", "TitleBar",
            "Separator", "SemanticZoom", "AppBar" };
        // Structure without a name, value or action of its own is walked
        // through, not listed.
        static readonly HashSet<string> Structural = new HashSet<string> { "Pane", "Group", "Custom",
            "Separator", "Image", "TitleBar", "ScrollBar", "Thumb", "Window" };
        // Synchord's own app, whichever copy of it runs.
        const string OwnApp = "Synchord";
        // Windows that ask for credentials or guard the session.
        static readonly HashSet<string> Protected = new HashSet<string>(StringComparer.OrdinalIgnoreCase) {
            "CredentialUIBroker", "consent", "LogonUI", "LockApp" };

        const int MaxWindows = 60, MaxElements = 300, MaxVisited = 3000, MaxDepth = 40,
            MaxOutput = 24000, MaxName = 200, MaxValue = 1000, MaxShot = 1600;
        const int ActionMilliseconds = 8000, InspectMilliseconds = 10000;

        static IUIAutomation automation;
        static IUIAutomationCacheRequest cache;
        static JavaScriptSerializer json;
        // Each conversation's latest inspection: its window and the controls
        // it named. References are numbered across conversations, so one
        // conversation's cannot name another's controls.
        sealed class Inspection
        {
            public IntPtr Window;
            public string Instance;
            public Dictionary<string, IUIAutomationElement> References = new Dictionary<string, IUIAutomationElement>();
        }
        static readonly Dictionary<string, Inspection> inspections = new Dictionary<string, Inspection>();
        static readonly List<string> owners = new List<string>();
        const int MaxOwners = 16;
        static int generation;
        // Which window a handle names (A-019): Windows hands a destroyed
        // window's handle out again -- in one process 32,766 windows later,
        // under 40 s apart (measured 2026-10-04) -- to another app's window or
        // the same app's. Each handle this helper names is watched from then
        // on, and every destruction of its window seen counts; a run of the
        // helper marks its own count, so what one run named is no window to
        // the next.
        static readonly object lifetimes = new object();
        static readonly Dictionary<IntPtr, int> destructions = new Dictionary<IntPtr, int>();
        static string run = NewRun();
        const int MaxWatched = 4096;
        static WinEventProc destroyed;
        static bool watching;

        delegate bool EnumProc(IntPtr hwnd, IntPtr data);
        delegate void WinEventProc(IntPtr hook, uint eventType, IntPtr hwnd, int idObject, int idChild, uint thread, uint time);
        [StructLayout(LayoutKind.Sequential)] struct MSG { public IntPtr hwnd; public uint message; public IntPtr wParam, lParam; public uint time; public int x, y, lPrivate; }
        [DllImport("user32.dll")] static extern IntPtr SetWinEventHook(uint eventMin, uint eventMax, IntPtr module, WinEventProc proc, uint process, uint thread, uint flags);
        [DllImport("user32.dll")] static extern int GetMessage(out MSG message, IntPtr hwnd, uint min, uint max);
        [DllImport("user32.dll")] static extern bool TranslateMessage(ref MSG message);
        [DllImport("user32.dll")] static extern IntPtr DispatchMessage(ref MSG message);
        [StructLayout(LayoutKind.Sequential)] struct RECT { public int Left, Top, Right, Bottom; }
        [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc proc, IntPtr data);
        [DllImport("user32.dll")] static extern bool IsWindow(IntPtr hwnd);
        [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
        [DllImport("user32.dll")] static extern bool IsIconic(IntPtr hwnd);
        [DllImport("user32.dll")] static extern bool IsZoomed(IntPtr hwnd);
        [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr hwnd, uint flags);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int max);
        [DllImport("user32.dll")] static extern int GetWindowTextLength(IntPtr hwnd);
        [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
        [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
        [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr hwnd, IntPtr hdc, uint flags);
        [StructLayout(LayoutKind.Sequential)] struct GUITHREADINFO { public int cbSize; public int flags; public IntPtr hwndActive, hwndFocus, hwndCapture, hwndMenuOwner, hwndMoveSize, hwndCaret; public RECT rcCaret; }
        [DllImport("user32.dll")] static extern bool GetGUIThreadInfo(uint threadId, ref GUITHREADINFO info);
        [DllImport("user32.dll")] static extern bool IsChild(IntPtr parent, IntPtr child);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool PostMessage(IntPtr hwnd, uint message, IntPtr wParam, IntPtr lParam);
        [DllImport("user32.dll")] static extern uint MapVirtualKey(uint code, uint mapType);
        [DllImport("user32.dll")] static extern int GetWindowLong(IntPtr hwnd, int index);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr hwnd, StringBuilder name, int max);
        [DllImport("user32.dll")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
        [DllImport("user32.dll")] static extern IntPtr GetWindowDpiAwarenessContext(IntPtr hwnd);
        [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr hwnd, int attribute, out RECT value, int size);
        [DllImport("dwmapi.dll", EntryPoint = "DwmGetWindowAttribute")] static extern int DwmGetCloaked(IntPtr hwnd, int attribute, out int value, int size);

        public static void Run()
        {
            // An MTA thread, as UI Automation clients should use.
            var thread = new Thread(Serve);
            thread.SetApartmentState(ApartmentState.MTA);
            thread.Start();
            thread.Join();
        }

        static void Serve()
        {
            // Physical pixels, so that a capture and its window agree.
            try { SetThreadDpiAwarenessContext(new IntPtr(-4)); } catch (EntryPointNotFoundException) { }
            var input = new StreamReader(Console.OpenStandardInput(), new UTF8Encoding(false));
            var output = new StreamWriter(Console.OpenStandardOutput(), new UTF8Encoding(false));
            output.AutoFlush = true;
            output.NewLine = "\n";
            json = new JavaScriptSerializer();
            json.MaxJsonLength = int.MaxValue;
            Start();
            output.WriteLine(json.Serialize(new Dictionary<string, object> { { "ready", 1 } }));
            string line;
            while ((line = input.ReadLine()) != null)
            {
                if (line.Trim().Length == 0) continue;
                object id = null;
                Dictionary<string, object> answer;
                try
                {
                    var request = json.DeserializeObject(line) as Dictionary<string, object>;
                    if (request == null) throw new Refusal("invalid", "The request is not an object.");
                    request.TryGetValue("id", out id);
                    answer = new Dictionary<string, object> { { "id", id }, { "ok", true }, { "result", Handle(request) } };
                }
                catch (Refusal refusal) { answer = Failure(id, refusal.Code, refusal.Message); }
                catch (COMException error) { answer = Failure(id, CodeOf(error), MessageOf(error)); }
                catch (Exception error) { answer = Failure(id, "failed", error.Message); }
                output.WriteLine(json.Serialize(answer));
            }
        }

        static void Start()
        {
            object instance = null;
            try { instance = Activator.CreateInstance(Type.GetTypeFromCLSID(new Guid("e22ad333-b25f-460c-83d0-0581107395c9"))); }
            catch (COMException) { }
            if (instance == null) instance = Activator.CreateInstance(Type.GetTypeFromCLSID(new Guid("ff48dba4-60ef-4201-aa87-54103eef594e")));
            automation = (IUIAutomation)instance;
            var second = instance as IUIAutomation2;
            if (second != null)
            {
                // A pattern call must not move the user's focus, and a hung app
                // must not hold the helper.
                second.SetAutoSetFocus(0);
                second.SetConnectionTimeout(3000);
                second.SetTransactionTimeout(8000);
            }
            cache = automation.CreateCacheRequest();
            foreach (int property in Cached) cache.AddProperty(property);
            WatchDestructions();
        }

        static string NewRun()
        {
            return Guid.NewGuid().ToString("N").Substring(0, 8);
        }

        // Windows' word that a window was destroyed, for every process,
        // delivered to a thread of this helper's own that waits for it.
        static void WatchDestructions()
        {
            var started = new ManualResetEvent(false);
            var thread = new Thread(() =>
            {
                destroyed = Destroyed;
                // EVENT_OBJECT_DESTROY, out of context, leaving this process out.
                watching = SetWinEventHook(0x8001, 0x8001, IntPtr.Zero, destroyed, 0, 0, 0x0002) != IntPtr.Zero;
                started.Set();
                if (!watching) return;
                MSG message;
                while (GetMessage(out message, IntPtr.Zero, 0, 0) > 0)
                {
                    TranslateMessage(ref message);
                    DispatchMessage(ref message);
                }
            });
            thread.IsBackground = true;
            thread.Start();
            started.WaitOne(5000);
        }

        static void Destroyed(IntPtr hook, uint eventType, IntPtr hwnd, int idObject, int idChild, uint thread, uint time)
        {
            // OBJID_WINDOW, CHILDID_SELF: the window itself.
            if (idObject != 0 || idChild != 0) return;
            lock (lifetimes)
            {
                int count;
                if (destructions.TryGetValue(hwnd, out count)) destructions[hwnd] = count + 1;
            }
        }

        // How many of a handle's windows this run has seen destroyed since it
        // began watching the handle; watched from now if it was not.
        static string Lifetime(IntPtr hwnd)
        {
            lock (lifetimes)
            {
                int count;
                if (!destructions.TryGetValue(hwnd, out count))
                {
                    // Too many to keep: everything named so far is named
                    // anew, so nothing is taken for the window it was.
                    if (destructions.Count >= MaxWatched) { destructions.Clear(); run = NewRun(); }
                    destructions[hwnd] = 0;
                }
                // Without the hook a destruction goes unseen: said so, rather
                // than claiming the window could be told from its successor.
                return run + (watching ? "." : "?") + count.ToString(CultureInfo.InvariantCulture);
            }
        }

        static Dictionary<string, object> Failure(object id, string code, string message)
        {
            return new Dictionary<string, object> { { "id", id }, { "ok", false }, { "code", code }, { "message", message } };
        }

        static string CodeOf(COMException error)
        {
            switch ((uint)error.ErrorCode)
            {
                case 0x80040201: return "staleReference";
                case 0x80040200: return "disabled";
                case 0x80040204: return "notInteractive";
                case 0x80131505: return "timeout";
                case 0x80070005: return "accessDenied";
                default: return "failed";
            }
        }

        static string MessageOf(COMException error)
        {
            switch (CodeOf(error))
            {
                case "staleReference": return "The control is gone; inspect the window again.";
                case "disabled": return "The control is disabled.";
                case "notInteractive": return "The control does not support that action.";
                case "timeout": return "The app did not answer in time.";
                case "accessDenied": return "The app runs with more rights than Synchord (as administrator), so it cannot be operated.";
                default: return error.Message;
            }
        }

        static object Handle(Dictionary<string, object> request)
        {
            var exclude = new HashSet<int>();
            object pids;
            if (request.TryGetValue("exclude", out pids) && pids is object[])
            {
                foreach (object pid in (object[])pids) if (pid is int) exclude.Add((int)pid);
            }
            switch (Text(request, "op"))
            {
                case "ping": return new Dictionary<string, object> { { "version", 1 } };
                case "list": return List(exclude);
                case "describe": return Describe(request, exclude);
                case "inspect": CheckInstance(request, Hwnd(request), CheckWindow(Hwnd(request), exclude)); return Inspect(Owner(request), Hwnd(request), exclude);
                case "click": return Click(Owner(request), Text(request, "reference"), exclude);
                case "type": return Replace(Owner(request), Text(request, "reference"), Text(request, "text"), exclude);
                case "press":
                    if (Text(request, "window") != null) CheckInstance(request, Hwnd(request), CheckWindow(Hwnd(request), exclude));
                    return Press(Owner(request), Text(request, "reference"), Text(request, "window") != null ? Hwnd(request) : IntPtr.Zero, Text(request, "keys"), exclude);
                case "screenshot": CheckInstance(request, Hwnd(request), CheckWindow(Hwnd(request), exclude)); return Screenshot(Hwnd(request), exclude);
                default: throw new Refusal("invalid", "Unsupported operation.");
            }
        }

        static string Text(Dictionary<string, object> request, string key)
        {
            object value;
            return request.TryGetValue(key, out value) ? value as string : null;
        }

        static string Owner(Dictionary<string, object> request)
        {
            return Text(request, "owner") ?? "";
        }

        static IntPtr Hwnd(Dictionary<string, object> request)
        {
            long value;
            string id = Text(request, "window");
            if (id == null || !long.TryParse(id, NumberStyles.None, CultureInfo.InvariantCulture, out value) || value <= 0)
                throw new Refusal("unknownWindow", "No open window has that id; list the windows again.");
            return new IntPtr(value);
        }

        static string Clip(string value, int max)
        {
            if (value == null) return null;
            value = value.Replace("\r\n", "\n");
            return value.Length <= max ? value : value.Substring(0, max) + "...";
        }

        static string ProcessName(int pid)
        {
            try { using (var process = Process.GetProcessById(pid)) return process.ProcessName; }
            catch (Exception) { return ""; }
        }

        static string Title(IntPtr hwnd)
        {
            var text = new StringBuilder(Math.Min(GetWindowTextLength(hwnd), 4096) + 1);
            GetWindowText(hwnd, text, text.Capacity);
            return text.ToString();
        }

        static int CheckWindow(IntPtr hwnd, HashSet<int> exclude)
        {
            if (!IsWindow(hwnd) || GetAncestor(hwnd, 2) != hwnd)
                throw new Refusal("unknownWindow", "No open window has that id; list the windows again.");
            uint pid;
            GetWindowThreadProcessId(hwnd, out pid);
            string process = ProcessName((int)pid);
            if (exclude.Contains((int)pid) || string.Equals(process, OwnApp, StringComparison.OrdinalIgnoreCase))
                throw new Refusal("ownWindow", "Synchord's own windows are off limits.");
            if (Protected.Contains(process))
                throw new Refusal("protectedWindow", "Windows that ask for credentials are off limits.");
            return (int)pid;
        }

        // Which window a handle names now: the process that owns it, when
        // that process started, and which of the handle's windows this is.
        // Windows reuses a closed window's handle, so a handle alone can name
        // another window later, of another app or of the same one (A-019).
        static string Instance(IntPtr hwnd, int pid)
        {
            string started;
            try
            {
                using (var process = Process.GetProcessById(pid))
                    started = process.StartTime.ToUniversalTime().Ticks.ToString(CultureInfo.InvariantCulture);
            }
            catch (Exception) { started = "?"; }
            return pid.ToString(CultureInfo.InvariantCulture) + ":" + started + ":" + Lifetime(hwnd);
        }

        // The window the request was prepared for, still: refused once its
        // handle names another window.
        static void CheckInstance(Dictionary<string, object> request, IntPtr hwnd, int pid)
        {
            string expected = Text(request, "instance");
            if (expected != null && expected != Instance(hwnd, pid))
                throw new Refusal("unknownWindow", "That window has closed; list the windows again.");
        }

        static Dictionary<string, object> WindowOf(IntPtr hwnd, int pid)
        {
            string app = ProcessName(pid);
            return new Dictionary<string, object> {
                { "window", hwnd.ToInt64().ToString(CultureInfo.InvariantCulture) },
                { "instance", Instance(hwnd, pid) },
                { "title", Clip(Title(hwnd), MaxName) },
                { "app", app.Length > 0 ? app + ".exe" : "unknown" },
                { "state", IsIconic(hwnd) ? "minimized" : IsZoomed(hwnd) ? "maximized" : "normal" } };
        }

        static object List(HashSet<int> exclude)
        {
            var windows = new List<object>();
            bool truncated = false;
            EnumProc visit = (hwnd, data) =>
            {
                if (!IsWindowVisible(hwnd) || GetWindowTextLength(hwnd) == 0) return true;
                int cloaked;
                if (DwmGetCloaked(hwnd, 14, out cloaked, 4) == 0 && cloaked != 0) return true;
                uint pid;
                GetWindowThreadProcessId(hwnd, out pid);
                string process = ProcessName((int)pid);
                if (exclude.Contains((int)pid) || Protected.Contains(process)
                    || string.Equals(process, OwnApp, StringComparison.OrdinalIgnoreCase)) return true;
                if (windows.Count >= MaxWindows) { truncated = true; return false; }
                windows.Add(WindowOf(hwnd, (int)pid));
                return true;
            };
            EnumWindows(visit, IntPtr.Zero);
            GC.KeepAlive(visit);
            return new Dictionary<string, object> { { "windows", windows }, { "truncated", truncated } };
        }

        static bool Flag(IUIAutomationElement element, int property)
        {
            object value = element.GetCachedPropertyValue(property);
            return value is bool && (bool)value;
        }

        static int Number(IUIAutomationElement element, int property)
        {
            object value = element.GetCachedPropertyValue(property);
            return value is int ? (int)value : -1;
        }

        static string Words(IUIAutomationElement element, int property)
        {
            return element.GetCachedPropertyValue(property) as string;
        }

        static string TypeOf(IUIAutomationElement element)
        {
            int type = Number(element, ControlType) - 50000;
            return type >= 0 && type < ControlTypes.Length ? ControlTypes[type] : "Custom";
        }

        static bool Clickable(IUIAutomationElement element)
        {
            return Flag(element, CanInvoke) || Flag(element, CanToggle) || Flag(element, CanSelect)
                || Flag(element, CanExpand)
                || (Flag(element, HasLegacy) && !string.IsNullOrEmpty(Words(element, DefaultAction)));
        }

        static bool Editable(IUIAutomationElement element)
        {
            return Flag(element, HasValue) && !Flag(element, ValueIsReadOnly) && !Flag(element, IsPassword)
                && TypeOf(element) != "TitleBar";
        }

        // A control as the Agent reads it, from its cached properties.
        static Dictionary<string, object> Describe(IUIAutomationElement element)
        {
            var record = new Dictionary<string, object>();
            string type = TypeOf(element);
            record["type"] = type;
            string name = Clip(Words(element, Name), MaxName);
            if (!string.IsNullOrEmpty(name)) record["name"] = name;
            bool password = Flag(element, IsPassword);
            if (Flag(element, HasValue) && !password && type != "TitleBar")
            {
                string value = Clip(Words(element, Value), MaxValue);
                if (value != null && (value.Length > 0 || type == "Edit" || type == "Document")) record["value"] = value;
            }
            string id = Words(element, AutomationId);
            if (!string.IsNullOrEmpty(id) && id.Length <= 64)
            {
                bool digits = true;
                foreach (char c in id) if (!char.IsDigit(c)) { digits = false; break; }
                if (!digits) record["id"] = id;
            }
            var states = new List<string>();
            bool enabled = Flag(element, IsEnabled);
            if (!enabled) states.Add("disabled");
            if (Flag(element, HasKeyboardFocus)) states.Add("focused");
            if (Flag(element, IsOffscreen)) states.Add("offscreen");
            if (password) states.Add("password");
            if (Flag(element, HasValue) && Flag(element, ValueIsReadOnly) && (type == "Edit" || type == "Document" || type == "ComboBox")) states.Add("readonly");
            if (Flag(element, CanToggle))
            {
                int toggle = Number(element, ToggleState);
                states.Add(toggle == 1 ? "checked" : toggle == 2 ? "mixed" : "unchecked");
            }
            if (Flag(element, CanExpand))
            {
                int expand = Number(element, ExpandState);
                if (expand == 0) states.Add("collapsed");
                else if (expand == 1 || expand == 2) states.Add("expanded");
            }
            if (Flag(element, CanSelect) && Flag(element, IsSelected)) states.Add("selected");
            if (states.Count > 0) record["states"] = states;
            var actions = new List<string>();
            if (enabled && Clickable(element)) actions.Add("click");
            if (enabled && Editable(element)) actions.Add("type");
            if (actions.Count > 0) record["actions"] = actions;
            return record;
        }

        static object Inspect(string owner, IntPtr hwnd, HashSet<int> exclude)
        {
            int pid = CheckWindow(hwnd, exclude);
            IUIAutomationElement root = automation.ElementFromHandle(hwnd);
            generation++;
            var inspection = new Inspection { Window = hwnd, Instance = Instance(hwnd, pid) };
            owners.Remove(owner);
            owners.Add(owner);
            if (owners.Count > MaxOwners)
            {
                inspections.Remove(owners[0]);
                owners.RemoveAt(0);
            }
            inspections[owner] = inspection;
            var state = new Walk { Walker = automation.GetControlViewWalker(), Exclude = exclude, Clock = Stopwatch.StartNew(), References = inspection.References };
            Visit(root, 0, state);
            return new Dictionary<string, object> {
                { "window", WindowOf(hwnd, pid) }, { "elements", state.Elements }, { "truncated", state.Truncated } };
        }

        sealed class Walk
        {
            public IUIAutomationTreeWalker Walker;
            public HashSet<int> Exclude;
            public Stopwatch Clock;
            public Dictionary<string, IUIAutomationElement> References;
            public List<object> Elements = new List<object>();
            public int Visited, Size;
            public bool Truncated;
        }

        static void Visit(IUIAutomationElement parent, int depth, Walk walk)
        {
            if (depth >= MaxDepth) return;
            IUIAutomationElement child = walk.Walker.GetFirstChildElementBuildCache(parent, cache);
            while (child != null)
            {
                if (walk.Truncated) return;
                if (++walk.Visited > MaxVisited || walk.Clock.ElapsedMilliseconds > InspectMilliseconds
                    || walk.Elements.Count >= MaxElements || walk.Size >= MaxOutput)
                {
                    walk.Truncated = true;
                    return;
                }
                if (!walk.Exclude.Contains(Number(child, ProcessId)))
                {
                    var record = Describe(child);
                    bool listed = record.ContainsKey("name") || record.ContainsKey("value")
                        || record.ContainsKey("actions") || !Structural.Contains((string)record["type"]);
                    if (listed)
                    {
                        string reference = generation.ToString(CultureInfo.InvariantCulture) + ":" + (walk.Elements.Count + 1).ToString(CultureInfo.InvariantCulture);
                        var entry = new Dictionary<string, object> { { "ref", reference }, { "depth", depth + 1 } };
                        foreach (var pair in record) entry[pair.Key] = pair.Value;
                        walk.References[reference] = child;
                        walk.Elements.Add(entry);
                        walk.Size += json.Serialize(entry).Length;
                    }
                    Visit(child, depth + 1, walk);
                }
                child = walk.Walker.GetNextSiblingElementBuildCache(child, cache);
            }
        }

        // The control a reference names, still in its window.
        static IUIAutomationElement Resolve(string owner, string reference, HashSet<int> exclude, out Dictionary<string, object> window)
        {
            Inspection inspection;
            IUIAutomationElement element;
            if (reference == null || !inspections.TryGetValue(owner, out inspection) || !inspection.References.TryGetValue(reference, out element))
                throw new Refusal("staleReference", "That reference is not from the latest inspection; inspect the window again.");
            int pid = CheckWindow(inspection.Window, exclude);
            if (Instance(inspection.Window, pid) != inspection.Instance)
                throw new Refusal("staleReference", "The window closed; inspect the windows again.");
            window = WindowOf(inspection.Window, pid);
            IUIAutomationElement current;
            try { current = element.BuildUpdatedCache(cache); }
            catch (COMException) { throw new Refusal("staleReference", "The control is gone; inspect the window again."); }
            if (exclude.Contains(Number(current, ProcessId))) throw new Refusal("ownWindow", "Synchord's own windows are off limits.");
            // An app can move a control into another window after it was
            // read; it is then not the control that was approved (A-019).
            if (!In(current, inspection.Window))
                throw new Refusal("staleReference", "The control is no longer in that window; inspect it again.");
            return current;
        }

        // Whether an element sits in `window` now: the nearest window of its
        // own or of its ancestors belongs to `window` -- as its child, or as
        // a popup it owns, such as a menu.
        static bool In(IUIAutomationElement element, IntPtr window)
        {
            try
            {
                IUIAutomationTreeWalker walker = automation.GetControlViewWalker();
                IUIAutomationElement current = element;
                for (int depth = 0; current != null && depth <= MaxDepth; depth++)
                {
                    object handle = current.GetCachedPropertyValue(NativeWindowHandle);
                    IntPtr own = handle is int ? new IntPtr((int)handle) : IntPtr.Zero;
                    if (own != IntPtr.Zero) return GetAncestor(own, 2) == window || GetAncestor(own, 3) == window;
                    current = walker.GetParentElementBuildCache(current, cache);
                }
            }
            catch (COMException) { }
            return false;
        }

        static object Describe(Dictionary<string, object> request, HashSet<int> exclude)
        {
            // Keys to press are checked here, before anyone is asked to allow them.
            string keys = Text(request, "keys");
            if (keys != null) ParseKeys(keys);
            string reference = Text(request, "reference");
            if (reference != null)
            {
                Dictionary<string, object> window;
                IUIAutomationElement element = Resolve(Owner(request), reference, exclude, out window);
                var control = Describe(element);
                control["password"] = Flag(element, IsPassword);
                control["editable"] = Editable(element);
                control["clickable"] = Clickable(element);
                return new Dictionary<string, object> { { "window", window }, { "element", control } };
            }
            if (Text(request, "window") != null)
            {
                IntPtr hwnd = Hwnd(request);
                var described = new Dictionary<string, object> { { "window", WindowOf(hwnd, CheckWindow(hwnd, exclude)) } };
                // Keys for a window go to what has its focus: named in the approval.
                if (keys != null)
                {
                    CheckFocusHere(hwnd);
                    IntPtr receiver = FocusIn(hwnd);
                    IUIAutomationElement focused = FocusedWithin(receiver);
                    try
                    {
                        var focus = Describe(focused ?? automation.ElementFromHandle(receiver).BuildUpdatedCache(cache));
                        focus["password"] = IsPasswordWindow(receiver) || (focused != null && Flag(focused, IsPassword));
                        described["focus"] = focus;
                    }
                    catch (COMException) { throw Unverified(); }
                }
                return described;
            }
            return new Dictionary<string, object>();
        }

        // One step of the keys to press: characters to type, or one key with
        // its modifiers.
        sealed class KeyStep
        {
            public string Characters;
            public ushort Key;
            public bool Ctrl, Alt, Shift;
        }

        const int MaxKeys = 256;
        static readonly Dictionary<string, ushort> NamedKeys = BuildNamedKeys();

        static Dictionary<string, ushort> BuildNamedKeys()
        {
            var keys = new Dictionary<string, ushort>(StringComparer.OrdinalIgnoreCase) {
                { "Enter", 0x0D }, { "Tab", 0x09 }, { "Escape", 0x1B }, { "Esc", 0x1B }, { "Space", 0x20 },
                { "Backspace", 0x08 }, { "Delete", 0x2E }, { "Del", 0x2E }, { "Insert", 0x2D },
                { "Home", 0x24 }, { "End", 0x23 }, { "PageUp", 0x21 }, { "PageDown", 0x22 },
                { "Up", 0x26 }, { "Down", 0x28 }, { "Left", 0x25 }, { "Right", 0x27 } };
            for (int number = 1; number <= 12; number++) keys["F" + number] = (ushort)(0x6F + number);
            for (char letter = 'A'; letter <= 'Z'; letter++) keys[letter.ToString()] = letter;
            for (char digit = '0'; digit <= '9'; digit++) keys[digit.ToString()] = digit;
            return keys;
        }

        // Characters as they are; {Enter}, {Ctrl+S} and the like for keys;
        // {{ and }} for braces themselves.
        static List<KeyStep> ParseKeys(string spec)
        {
            if (string.IsNullOrEmpty(spec) || spec.Length > MaxKeys)
                throw new Refusal("invalidKeys", "The keys are missing or longer than " + MaxKeys + " characters.");
            var steps = new List<KeyStep>();
            var characters = new StringBuilder();
            Action flush = () =>
            {
                if (characters.Length == 0) return;
                steps.Add(new KeyStep { Characters = characters.ToString() });
                characters.Clear();
            };
            for (int index = 0; index < spec.Length; index++)
            {
                char at = spec[index];
                bool doubled = index + 1 < spec.Length && spec[index + 1] == at;
                if ((at == '{' || at == '}') && doubled) { characters.Append(at); index++; continue; }
                if (at == '}') throw new Refusal("invalidKeys", "A } without its {: write }} for a brace.");
                if (at == '\r') continue;
                if (at == '\n') { flush(); steps.Add(new KeyStep { Key = 0x0D }); continue; }
                if (at != '{') { characters.Append(at); continue; }
                int end = spec.IndexOf('}', index + 1);
                if (end < 0) throw new Refusal("invalidKeys", "A { without its }: write {{ for a brace.");
                flush();
                steps.Add(KeyOf(spec.Substring(index + 1, end - index - 1)));
                index = end;
            }
            flush();
            return steps;
        }

        static KeyStep KeyOf(string chord)
        {
            var step = new KeyStep();
            string[] parts = chord.Split('+');
            for (int part = 0; part < parts.Length - 1; part++)
            {
                string modifier = parts[part].Trim();
                if (modifier.Equals("Ctrl", StringComparison.OrdinalIgnoreCase) || modifier.Equals("Control", StringComparison.OrdinalIgnoreCase)) step.Ctrl = true;
                else if (modifier.Equals("Alt", StringComparison.OrdinalIgnoreCase)) step.Alt = true;
                else if (modifier.Equals("Shift", StringComparison.OrdinalIgnoreCase)) step.Shift = true;
                else throw new Refusal("invalidKeys", "Unknown modifier in {" + chord + "}: use Ctrl, Alt or Shift.");
            }
            ushort key;
            if (!NamedKeys.TryGetValue(parts[parts.Length - 1].Trim(), out key))
                throw new Refusal("invalidKeys", "Unknown key {" + chord + "}: use Enter, Tab, Escape, Space, Backspace, Delete, Insert, Home, End, PageUp, PageDown, Up, Down, Left, Right, F1 to F12, a letter or a digit.");
            step.Key = key;
            return step;
        }

        // The window that has the focus on the GUI thread that runs `window`:
        // where some frameworks send keys whichever of their windows gets them.
        static IntPtr ThreadFocus(IntPtr window)
        {
            uint pid;
            uint thread = GetWindowThreadProcessId(window, out pid);
            var info = new GUITHREADINFO();
            info.cbSize = Marshal.SizeOf(typeof(GUITHREADINFO));
            return GetGUIThreadInfo(thread, ref info) ? info.hwndFocus : IntPtr.Zero;
        }

        // WPF hands a key posted to any of an app's windows to whatever has
        // the focus in its active one: measured on 2026-09-30, keys posted to
        // one window typed into another window's password field. Keys are
        // therefore sent only while the focus of the target's thread is in the
        // target's own window (or nowhere).
        static void CheckFocusHere(IntPtr target)
        {
            IntPtr root = GetAncestor(target, 2);
            IntPtr focus = ThreadFocus(target);
            if (focus != IntPtr.Zero && focus != root && !IsChild(root, focus))
                throw new Refusal("focusElsewhere", "Another window of this app has the focus, and the keys could reach it instead. Press them in that window, or once this one is the app's active window.");
        }

        // Where the keys go in a window: what has its focus, else the window.
        static IntPtr FocusIn(IntPtr window)
        {
            uint pid;
            uint thread = GetWindowThreadProcessId(window, out pid);
            var info = new GUITHREADINFO();
            info.cbSize = Marshal.SizeOf(typeof(GUITHREADINFO));
            if (GetGUIThreadInfo(thread, ref info) && info.hwndFocus != IntPtr.Zero && (info.hwndFocus == window || IsChild(window, info.hwndFocus)))
                return info.hwndFocus;
            return window;
        }

        // A password field by UI Automation's word, or by its edit control's
        // style. A check that cannot be made refuses rather than allows (A-020).
        static bool IsPasswordWindow(IntPtr hwnd)
        {
            var name = new StringBuilder(256);
            GetClassName(hwnd, name, name.Capacity);
            if (name.ToString().IndexOf("EDIT", StringComparison.OrdinalIgnoreCase) >= 0 && (GetWindowLong(hwnd, -16) & 0x20) != 0) return true;
            try
            {
                object value = automation.ElementFromHandle(hwnd).GetCurrentPropertyValue(IsPassword);
                return value is bool && (bool)value;
            }
            catch (COMException) { throw Unverified(); }
        }

        static Refusal Unverified()
        {
            return new Refusal("unverified", "Synchord cannot tell what has the focus in that window, so it sends no keys there.");
        }

        // The control that holds the focus inside a window, when UI Automation
        // says: a window without windows of its own for its controls (a browser,
        // WPF) takes keys for one of them, which its own handle does not name.
        // Null when none says it has the focus (the window is not active).
        static IUIAutomationElement FocusedWithin(IntPtr hwnd)
        {
            try
            {
                IUIAutomationElement found = automation.ElementFromHandle(hwnd).FindFirst(7, automation.CreatePropertyCondition(HasKeyboardFocus, true));
                return found == null ? null : found.BuildUpdatedCache(cache);
            }
            catch (COMException) { throw Unverified(); }
        }

        static IntPtr KeyData(ushort key, bool up, bool alt)
        {
            uint scan = MapVirtualKey(key, 0) & 0xFF;
            uint data = 1u | (scan << 16);
            if ((key >= 0x21 && key <= 0x28) || key == 0x2D || key == 0x2E) data |= 1u << 24;
            if (alt) data |= 1u << 29;
            if (up) data |= (1u << 30) | (1u << 31);
            return new IntPtr(unchecked((int)data));
        }

        static void Post(IntPtr hwnd, uint message, ushort key, bool up, bool alt)
        {
            if (!PostMessage(hwnd, message, new IntPtr(key), KeyData(key, up, alt)))
                throw new Refusal("failed", "The window did not take the keys.");
        }

        // As window messages, in order: the window is not brought forward and
        // the keyboard is not touched. Alt makes a key a system key, as on the
        // keyboard, so that Alt with a letter opens a menu. The app turns a
        // key into its character only as it handles it, after whatever was
        // already waiting, so each key is given a moment before what follows.
        static void Send(IntPtr hwnd, List<KeyStep> steps)
        {
            foreach (var step in steps)
            {
                if (step.Characters != null)
                {
                    foreach (char unit in step.Characters)
                        if (!PostMessage(hwnd, 0x0102, new IntPtr(unit), new IntPtr(1))) throw new Refusal("failed", "The window did not take the keys.");
                    continue;
                }
                uint down = step.Alt ? 0x0104u : 0x0100u, up = step.Alt ? 0x0105u : 0x0101u;
                if (step.Ctrl) Post(hwnd, 0x0100, 0x11, false, step.Alt);
                if (step.Shift) Post(hwnd, 0x0100, 0x10, false, step.Alt);
                Post(hwnd, down, step.Key, false, step.Alt);
                Post(hwnd, up, step.Key, true, step.Alt);
                if (step.Shift) Post(hwnd, 0x0101, 0x10, true, step.Alt);
                if (step.Ctrl) Post(hwnd, 0x0101, 0x11, true, step.Alt);
                Thread.Sleep(40);
            }
        }

        static object Press(string owner, string reference, IntPtr window, string keys, HashSet<int> exclude)
        {
            var steps = ParseKeys(keys);
            IntPtr target;
            string to;
            IUIAutomationElement element = null;
            if (reference != null)
            {
                Dictionary<string, object> described;
                element = Resolve(owner, reference, exclude, out described);
                if (Flag(element, IsPassword)) throw new Refusal("password", "Password fields are off limits.");
                if (!Flag(element, IsEnabled)) throw new Refusal("disabled", "The control is disabled.");
                object handle = element.GetCachedPropertyValue(NativeWindowHandle);
                IntPtr own = handle is int ? new IntPtr((int)handle) : IntPtr.Zero;
                if (own != IntPtr.Zero) { target = own; to = "the control"; }
                else
                {
                    target = FocusIn(new IntPtr(long.Parse((string)described["window"], CultureInfo.InvariantCulture)));
                    to = "what has the focus in its window (the control has no window of its own)";
                }
            }
            else
            {
                if (window == IntPtr.Zero) throw new Refusal("invalid", "Press needs a control or a window.");
                CheckWindow(window, exclude);
                target = FocusIn(window);
                to = "what has the focus in the window";
            }
            uint pid;
            GetWindowThreadProcessId(target, out pid);
            if (exclude.Contains((int)pid)) throw new Refusal("ownWindow", "Synchord's own windows are off limits.");
            // A password field that has the focus is as off limits as one named:
            // the window that takes the keys, and what inside it holds the focus.
            CheckFocusHere(target);
            if (IsPasswordWindow(target)) throw new Refusal("password", "Password fields are off limits.");
            IUIAutomationElement focused = FocusedWithin(target);
            if (focused != null && Flag(focused, IsPassword)) throw new Refusal("password", "Password fields are off limits.");
            // A named control without a window of its own gets the keys only
            // when it is what holds the focus: otherwise they would go to
            // something other than what was approved.
            if (element != null && to != "the control" && (focused == null || automation.CompareElements(focused, element) == 0))
                throw new Refusal("notFocused", "The keys would go to whatever has the focus in its window, which is not this control. Click the control first, or press the keys in the window.");
            Send(target, steps);
            // The app handles them in its own time; give it a moment before reading back.
            Thread.Sleep(200);
            var result = new Dictionary<string, object> {
                { "done", "pressed" }, { "keys", keys }, { "to", to },
                { "note", "Sent as window messages, not with the keyboard: the window stays where it is. Some apps ignore Ctrl or Shift shortcuts sent this way; inspect to see what changed." } };
            if (element != null)
            {
                try { result["element"] = Describe(element.BuildUpdatedCache(cache)); }
                catch (COMException) { }
            }
            return result;
        }

        // Runs a pattern call on its own thread: an app may not return from
        // one until a dialog it opened closes.
        static bool Act(Action action)
        {
            Exception failure = null;
            var thread = new Thread(() => { try { action(); } catch (Exception error) { failure = error; } });
            thread.IsBackground = true;
            thread.SetApartmentState(ApartmentState.MTA);
            thread.Start();
            if (!thread.Join(ActionMilliseconds)) return false;
            if (failure is COMException) throw (COMException)failure;
            if (failure != null) throw new Refusal("failed", failure.Message);
            return true;
        }

        static Dictionary<string, object> After(string done, bool finished, IUIAutomationElement element)
        {
            var result = new Dictionary<string, object> { { "done", done } };
            if (!finished)
            {
                result["pending"] = true;
                result["note"] = "The app has not finished acting on it; it may have opened a dialog. List or inspect again to see.";
                return result;
            }
            try { result["element"] = Describe(element.BuildUpdatedCache(cache)); }
            catch (COMException) { result["note"] = "The control is gone now, which the action may have caused."; }
            return result;
        }

        static object Click(string owner, string reference, HashSet<int> exclude)
        {
            Dictionary<string, object> window;
            IUIAutomationElement element = Resolve(owner, reference, exclude, out window);
            if (!Flag(element, IsEnabled)) throw new Refusal("disabled", "The control is disabled.");
            string done;
            Action action;
            if (Flag(element, CanInvoke))
            {
                done = "invoked";
                action = () => ((IUIAutomationInvokePattern)element.GetCurrentPattern(InvokePattern)).Invoke();
            }
            else if (Flag(element, CanToggle))
            {
                done = "toggled";
                action = () => ((IUIAutomationTogglePattern)element.GetCurrentPattern(TogglePattern)).Toggle();
            }
            else if (Flag(element, CanSelect))
            {
                done = "selected";
                action = () => ((IUIAutomationSelectionItemPattern)element.GetCurrentPattern(SelectionItemPattern)).Select();
            }
            else if (Flag(element, CanExpand))
            {
                var pattern = (IUIAutomationExpandCollapsePattern)element.GetCurrentPattern(ExpandCollapsePattern);
                if (Number(element, ExpandState) == 1) { done = "collapsed"; action = () => pattern.Collapse(); }
                else { done = "expanded"; action = () => pattern.Expand(); }
            }
            else if (Flag(element, HasLegacy) && !string.IsNullOrEmpty(Words(element, DefaultAction)))
            {
                done = "default action: " + Words(element, DefaultAction);
                action = () => ((IUIAutomationLegacyIAccessiblePattern)element.GetCurrentPattern(LegacyPattern)).DoDefaultAction();
            }
            else throw new Refusal("notInteractive", "The control has no action a click can take without the mouse.");
            return After(done, Act(action), element);
        }

        static object Replace(string owner, string reference, string text, HashSet<int> exclude)
        {
            if (text == null) throw new Refusal("invalid", "Type needs text.");
            Dictionary<string, object> window;
            IUIAutomationElement element = Resolve(owner, reference, exclude, out window);
            if (Flag(element, IsPassword)) throw new Refusal("password", "Password fields are off limits.");
            if (!Flag(element, IsEnabled)) throw new Refusal("disabled", "The control is disabled.");
            if (!Editable(element)) throw new Refusal("notEditable", "The control does not take text.");
            var pattern = (IUIAutomationValuePattern)element.GetCurrentPattern(ValuePattern);
            return After("replaced", Act(() => pattern.SetValue(text)), element);
        }

        static object Screenshot(IntPtr hwnd, HashSet<int> exclude)
        {
            int pid = CheckWindow(hwnd, exclude);
            if (IsIconic(hwnd)) throw new Refusal("minimized", "The window is minimized; the user can restore it.");
            // The window and its visible frame, without the invisible resize
            // borders, in physical pixels (this thread is per-monitor aware).
            RECT outer, frame;
            if (!GetWindowRect(hwnd, out outer)) throw new Refusal("unknownWindow", "No open window has that id; list the windows again.");
            bool framed = DwmGetWindowAttribute(hwnd, 9, out frame, Marshal.SizeOf(typeof(RECT))) == 0;
            Bitmap full = null;
            Rectangle area = Rectangle.Empty;
            bool blank;
            IntPtr previous = IntPtr.Zero;
            // Drawn in the window's own DPI context, so that the picture is as
            // large as what the window draws, scaled by Windows or not.
            try { previous = SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(hwnd)); }
            catch (EntryPointNotFoundException) { }
            try
            {
                RECT drawn;
                GetWindowRect(hwnd, out drawn);
                int width = drawn.Right - drawn.Left, height = drawn.Bottom - drawn.Top;
                if (width <= 0 || height <= 0 || width > 16384 || height > 16384) throw new Refusal("failed", "The window has no area to capture.");
                area = Visible(width, height, outer, framed ? (RECT?)frame : null);
                // PW_RENDERFULLCONTENT, the window as the compositor shows it,
                // covered or not; what browsers and newer apps draw needs it.
                // A window the compositor has not drawn (never on a screen)
                // comes out blank, and then the window paints itself instead.
                full = Print(hwnd, width, height, 2);
                blank = Blank(full, area);
                if (blank)
                {
                    Bitmap painted = Print(hwnd, width, height, 0);
                    if (painted != null && !Blank(painted, area))
                    {
                        if (full != null) full.Dispose();
                        full = painted;
                        blank = false;
                    }
                    else if (painted != null) painted.Dispose();
                }
            }
            finally
            {
                if (previous != IntPtr.Zero) SetThreadDpiAwarenessContext(previous);
            }
            if (full == null) throw new Refusal("failed", "The window could not be captured.");
            using (full)
            {
                double scale = Math.Min(1.0, Math.Min((double)MaxShot / area.Width, (double)MaxShot / area.Height));
                int outWidth = Math.Max(1, (int)Math.Round(area.Width * scale));
                int outHeight = Math.Max(1, (int)Math.Round(area.Height * scale));
                using (var shot = new Bitmap(outWidth, outHeight, PixelFormat.Format24bppRgb))
                {
                    using (var graphics = Graphics.FromImage(shot))
                    {
                        graphics.InterpolationMode = InterpolationMode.HighQualityBicubic;
                        graphics.DrawImage(full, new Rectangle(0, 0, outWidth, outHeight), area, GraphicsUnit.Pixel);
                    }
                    using (var png = new MemoryStream())
                    {
                        shot.Save(png, ImageFormat.Png);
                        var result = new Dictionary<string, object> {
                            { "window", WindowOf(hwnd, pid) }, { "width", outWidth }, { "height", outHeight },
                            { "dataUrl", "data:image/png;base64," + Convert.ToBase64String(png.ToArray()) } };
                        // Said, so that an empty picture is not read as the window's content.
                        if (blank) result["note"] = "The window showed nothing to capture below its title bar; it may be off screen, or drawn in a way Windows cannot copy. Inspect it instead.";
                        return result;
                    }
                }
            }
        }

        // The part of a width x height picture of the window that is its
        // visible frame, without the invisible resize borders: the frame's
        // physical insets, scaled to the picture.
        static Rectangle Visible(int width, int height, RECT outer, RECT? frame)
        {
            var whole = new Rectangle(0, 0, width, height);
            int outerWidth = outer.Right - outer.Left, outerHeight = outer.Bottom - outer.Top;
            if (frame == null || outerWidth <= 0 || outerHeight <= 0) return whole;
            RECT inner = frame.Value;
            double x = (double)width / outerWidth, y = (double)height / outerHeight;
            var visible = Rectangle.Intersect(whole, Rectangle.FromLTRB(
                (int)Math.Round((inner.Left - outer.Left) * x), (int)Math.Round((inner.Top - outer.Top) * y),
                (int)Math.Round((inner.Right - outer.Left) * x), (int)Math.Round((inner.Bottom - outer.Top) * y)));
            return visible.Width > 0 && visible.Height > 0 ? visible : whole;
        }

        static Bitmap Print(IntPtr hwnd, int width, int height, uint flags)
        {
            var bitmap = new Bitmap(width, height, PixelFormat.Format32bppArgb);
            bool printed;
            using (var graphics = Graphics.FromImage(bitmap))
            {
                IntPtr hdc = graphics.GetHdc();
                try { printed = PrintWindow(hwnd, hdc, flags); }
                finally { graphics.ReleaseHdc(hdc); }
            }
            if (printed) return bitmap;
            bitmap.Dispose();
            return null;
        }

        // Whether the picture is one color inside the visible frame, below
        // the title bar: nothing drawn.
        static bool Blank(Bitmap bitmap, Rectangle area)
        {
            if (bitmap == null) return true;
            int inset = Math.Min(4, Math.Min(area.Width, area.Height) / 4);
            int left = area.Left + inset, right = area.Right - 1 - inset;
            int top = area.Top + Math.Min(area.Height / 2, Math.Max(40, area.Height / 8)), bottom = area.Bottom - 1 - inset;
            if (right <= left || bottom <= top) return false;
            int first = bitmap.GetPixel(left, top).ToArgb();
            for (int row = 0; row < 24; row++)
            {
                int y = top + (bottom - top) * row / 23;
                for (int column = 0; column < 24; column++)
                {
                    int x = left + (right - left) * column / 23;
                    if (bitmap.GetPixel(x, y).ToArgb() != first) return false;
                }
            }
            return true;
        }
    }
}
'@
[SynchordWindows.Helper]::Run()
