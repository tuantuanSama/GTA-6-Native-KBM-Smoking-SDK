using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Markup;
using System.Xml.Linq;
using Forms = System.Windows.Forms;

internal sealed class Launcher
{
    internal const string GameExe = "game_scarlett_master.exe";
    readonly Window window;
    readonly string root, user, profile, sharedData;
    readonly RadioButton borderless;
    readonly RadioButton[] pictures;
    static readonly string[] Heights = { "1440", "1080", "720", "626", "540" };
    static readonly string[] Modes = { "balanced", "dlaa", "quality", "balanced", "performance" };
    readonly TextBox folder;
    readonly CheckBox nvidiaMfg;
    readonly Button launch;
    readonly ProgressBar startupBar;
    readonly LaunchProgress progress = new LaunchProgress();
    readonly System.Windows.Threading.DispatcherTimer refreshTimer;
    bool running, ready;
    int nativeGameId;
    WindowState? previousWindowState;

    [DllImport("user32.dll")]
    static extern IntPtr GetForegroundWindow();

    [DllImport("user32.dll")]
    static extern bool SetForegroundWindow(IntPtr window);

    [STAThread]
    public static void Main(string[] args)
    {
        try {
            using (var gate = new Mutex(false, @"Local\VIctory.Scarlett.ContextHotkey.Sdr.Panel.v1")) {
                bool acquired;
                try { acquired = gate.WaitOne(0); } catch (AbandonedMutexException) { acquired = true; }
                if (!acquired) { MessageBox.Show("启动面板已打开，请切换到现有窗口。", "VIctory"); return; }
                try {
                    var app = new Application();
                    var launcher = new Launcher(AppDomain.CurrentDomain.BaseDirectory, Path.Combine(
                        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "VIctory", "Context-Hotkey-SDR-Panel"));
                    if(args.Length == 1 && args[0] == "--play") {
                        EventHandler start = null;
                        start = async delegate {
                            launcher.window.ContentRendered -= start;
                            await launcher.StartGame();
                        };
                        launcher.window.ContentRendered += start;
                    }
                    app.Run(launcher.window);
                } finally { gate.ReleaseMutex(); }
            }
        } catch (Exception ex) { MessageBox.Show(ex.Message, "VIctory 启动器"); }
    }

    internal Launcher(string packageRoot, string userRoot)
    {
        root = packageRoot; user = userRoot;

        string victoryHome = Directory.GetParent(user).FullName;
        profile = Path.Combine(user, "runtime-profile");
        sharedData = Path.Combine(victoryHome, "NVIDIA-2026.11.28.01", "data");
        using (var stream = Assembly.GetExecutingAssembly().GetManifestResourceStream("Panel.xaml"))
            window = (Window)XamlReader.Load(stream);
        window.Title = window.Title + " · 按键工作台";
        folder = Find<TextBox>("GameDir");
        nvidiaMfg = Find<CheckBox>("NvidiaMfg");
        launch = Find<Button>("Launch");
        startupBar = Find<ProgressBar>("StartupBar");
        refreshTimer = new System.Windows.Threading.DispatcherTimer { Interval = TimeSpan.FromMilliseconds(500) };
        refreshTimer.Tick += delegate {
            if (!running) return;
            RefreshProgress();
            HandOffGameFocus();
        };
        borderless = Find<RadioButton>("Borderless");
        pictures = Heights.Select(h => Find<RadioButton>("Picture" + h)).ToArray();
        var saved = ReadSettings(user);
        var previous = saved ?? ReadSettings(Path.Combine(victoryHome, "Native-Hot-SDR-Panel")) ?? ReadSettings(Path.Combine(victoryHome, "Broadside-HDR-Panel-Native-Hot")) ?? ReadSettings(Path.Combine(victoryHome, "NVIDIA-Picture-Panel"));
        bool fullscreen = previous != null && (string)previous.Element("displayMode") == "borderless";
        (fullscreen ? borderless : Find<RadioButton>("Windowed")).IsChecked = true;
        int picture = Array.IndexOf(Heights, previous == null ? null : (string)previous.Element("picture"));
        pictures[picture < 0 ? Array.IndexOf(Heights, "1440") : picture].IsChecked = true;
        folder.Text = previous == null ? "" : (string)previous.Element("game") ?? "";
        if (String.IsNullOrWhiteSpace(folder.Text)) {
            string nearby = Path.GetFullPath(Path.Combine(root, "..", "GTA6.Xbox.v1.0.2.1"));
            if (File.Exists(Path.Combine(nearby, GameExe))) folder.Text = nearby;
        }
        nvidiaMfg.IsChecked = MfgEnabled(saved);
        Find<Button>("Browse").Click += delegate {
            using (var picker = new Forms.FolderBrowserDialog()) {
                picker.Description = "选择包含 " + GameExe + " 的文件夹";
                picker.ShowNewFolderButton = false;
                if (Directory.Exists(folder.Text)) picker.SelectedPath = folder.Text;
                if (picker.ShowDialog(new Owner(window)) == Forms.DialogResult.OK) folder.Text = picker.SelectedPath;
            }
        };
        folder.TextChanged += delegate { Refresh(); };
        launch.Click += async delegate { await StartGame(); };
        nvidiaMfg.Checked += delegate { Refresh(); };
        nvidiaMfg.Unchecked += delegate { Refresh(); };
        Find<Button>("Saves").Click += delegate { OpenSaves(); };
        Find<Button>("ReplaceSave").Click += async delegate { await ReplaceSave(); };
        Find<Button>("SaveBackups").Click += delegate { OpenPath(Path.Combine(TitleData, "save-backups"), true); };
        Find<Button>("Logs").Click += delegate { OpenPath(Path.Combine(profile, "logs"), true); };
        Find<Button>("Guide").Click += delegate { OpenPath(Path.Combine(root,"互动改键与鼠标修订说明.txt"), false); };
        window.Closing += delegate(object sender, System.ComponentModel.CancelEventArgs e) {
            if (running) {
                e.Cancel = true; window.WindowState = WindowState.Minimized;
            } else {
                try { Save(); } catch (Exception ex) { MessageBox.Show(window, ex.Message, "保存设置失败"); }
            }
        };
        ready = true; Refresh();
    }
    string TitleData { get { return Path.Combine(sharedData, SaveReplacement.TitleId); } }
    string SaveDirectory { get { return Path.Combine(TitleData, "saves"); } }
    void OpenSaves() {
        var path = SaveDirectory;
        if (Directory.Exists(path)) { OpenPath(path, false); return; }
        if (OpenPath(sharedData, true)) Status("存档将在首次保存后出现", path);
    }
    static bool IsGameRunning() {
        var games = Process.GetProcessesByName("victory").Concat(Process.GetProcessesByName("victory-native")).ToArray();
        bool active = games.Length != 0;
        foreach (var game in games) game.Dispose();
        return active;
    }
    static void RequireGameClosed() {
        if (IsGameRunning()) throw new IOException("请先在游戏里保存进度并退出，再替换存档。");
    }
    async Task ReplaceSave() {
        if (running) return;
        try {
            RequireGameClosed();
            string target = TitleData;
            const string edition = "共用";
            var picker = new Microsoft.Win32.OpenFileDialog {
                Title = "选择要替换到" + edition + "的存档",
                Filter = "GTA VI 存档 ZIP (*.zip)|*.zip",
                CheckFileExists = true
            };
            string gameSaves = Path.Combine((folder.Text ?? "").Trim().Trim('"'), "Saves");
            if (Directory.Exists(gameSaves)) picker.InitialDirectory = gameSaves;
            else if (Directory.Exists(Path.Combine(target, "save-backups")))
                picker.InitialDirectory = Path.Combine(target, "save-backups");
            if (picker.ShowDialog(window) != true) return;
            string question = "把“" + Path.GetFileName(picker.FileName) + "”导入" + edition +
                "并替换现有存档吗？旧存档会自动备份。";
            if (MessageBox.Show(window, question, "替换存档", MessageBoxButton.OKCancel,
                MessageBoxImage.Question, MessageBoxResult.Cancel) != MessageBoxResult.OK) return;
            Busy(true);
            try {
                launch.Content = "替换中";
                Status("正在替换" + edition + "存档", Path.GetFileName(picker.FileName));
                string source = picker.FileName;
                var backup = await Task.Run(() => SaveReplacement.Replace(source, target, RequireGameClosed));
                Status(edition + "存档已替换", backup == null ? "下次启动时读取新存档。" : "旧存档备份：" + backup);
            } finally { Busy(false); }
        } catch (Exception ex) {
            Status("存档替换未完成", ex.Message);
            MessageBox.Show(window, ex.Message, "存档替换未完成", MessageBoxButton.OK, MessageBoxImage.Warning);
        }
    }
    int PictureIndex() { return Array.FindIndex(pictures, p => p.IsChecked == true); }
    int FramegenMode() { return nvidiaMfg.IsChecked == true ? 4 : 2; }
    internal static bool MfgEnabled(XElement settings) {
        if (settings == null) return false;
        string enabled = (string)settings.Element("nvidiaMfg");
        return enabled == null ? (string)settings.Element("framegen") == "4" :
            String.Equals(enabled, "true", StringComparison.OrdinalIgnoreCase);
    }
    static XElement ReadSettings(string directory) {
        var file=Path.Combine(directory,"settings.xml");
        if(!File.Exists(file)) return null;
        try { return XDocument.Load(file).Element("settings"); }
        catch(System.Xml.XmlException) { return null; }
        catch(IOException) { return null; }
    }
    sealed class Owner : Forms.IWin32Window {
        public IntPtr Handle { get; private set; }
        public Owner(Window w) { Handle = new System.Windows.Interop.WindowInteropHelper(w).Handle; }
    }
    T Find<T>(string n) where T : class { return (T)window.FindName(n); }
    void Status(string main, string detail) {
        Find<TextBlock>("Status").Text = main;
        Find<TextBlock>("Detail").Text = detail;
    }
    internal static string GamePath(string input)
    {
        string path = (input ?? "").Trim().Trim('"');
        if (path.Length == 0) throw new IOException("请选择游戏目录。");
        if (!Path.IsPathRooted(path)) throw new IOException("请输入完整路径或点击浏览。");
        path = Path.GetFullPath(path);
        if (String.Equals(Path.GetFileName(path), GameExe, StringComparison.OrdinalIgnoreCase)) path = Path.GetDirectoryName(path);
        if (!File.Exists(Path.Combine(path, GameExe))) throw new IOException("目录中缺少 " + GameExe + "。");
        if (!File.Exists(Path.Combine(path, "shaders.rpf"))) throw new IOException("目录中缺少 shaders.rpf，请选择完整的游戏目录。");
        return path;
    }
    void Refresh()
    {
        if (!ready || running) return;
        Find<Button>("Saves").ToolTip = SaveDirectory;
        Find<Button>("ReplaceSave").ToolTip = "从 ZIP 替换新旧启动器共用的存档";
        Find<Button>("SaveBackups").ToolTip = Path.Combine(TitleData, "save-backups");
        Find<Button>("Logs").ToolTip = Path.Combine(profile, "logs");
        try {
            GamePath(folder.Text);
            CheckRuntime(FramegenMode());
            Status("就绪", "互动改键插件 · SDR");
            launch.IsEnabled = true;
        } catch (Exception e) { launch.IsEnabled = false; Status("未就绪", e.Message); }
    }
    void Save()
    {
        Directory.CreateDirectory(user);
        var dest = Path.Combine(user,"settings.xml");
        var tmp = dest + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try {
            new XDocument(new XElement("settings",new XElement("game",folder.Text),
                new XElement("displayMode",borderless.IsChecked == true ? "borderless" : "windowed"),
                new XElement("picture",Heights[PictureIndex()]),
                new XElement("nvidiaMfg",nvidiaMfg.IsChecked == true))).Save(tmp);
            if (File.Exists(dest)) File.Replace(tmp, dest, null); else File.Move(tmp, dest);
        } finally { if (File.Exists(tmp)) File.Delete(tmp); }
    }
    bool OpenPath(string path, bool directory)
    {
        try {
            if (directory) Directory.CreateDirectory(path);
            Process.Start(new ProcessStartInfo(path) {UseShellExecute=true});
            return true;
        } catch (Exception e) { Status("无法打开", e.Message); return false; }
    }
    void Busy(bool busy) {
        running = busy;
        Find<StackPanel>("DisplayOptions").IsEnabled = Find<StackPanel>("PictureOptions").IsEnabled = !busy;
        folder.IsEnabled = nvidiaMfg.IsEnabled = !busy;
        Find<Button>("Browse").IsEnabled = !busy;
        Find<Button>("ReplaceSave").IsEnabled = !busy;
        Find<Button>("SaveBackups").IsEnabled = !busy;
        launch.IsEnabled = !busy;
        launch.Content = busy ? "运行中" : "启动游戏";
    }
    static int Run(ProcessStartInfo info, StreamWriter log, Action<string> onLine, Action<int> started = null)
    {
        using (var proc = new Process { StartInfo=info }) {
            DataReceivedEventHandler receive = delegate(object sender, DataReceivedEventArgs e) {
                if(e.Data == null) return;
                lock(log) {log.WriteLine(e.Data); if(onLine!=null) onLine(e.Data);}
            };
            proc.OutputDataReceived+=receive; proc.ErrorDataReceived+=receive;
            proc.Start(); proc.BeginOutputReadLine(); proc.BeginErrorReadLine();
            if (started != null) started(proc.Id);
            proc.WaitForExit();
            return proc.ExitCode;
        }
    }
    void HandOffGameFocus() {
        if (nativeGameId == 0) return;
        IntPtr target;
        try {
            using (var game = Process.GetProcessById(nativeGameId)) target = game.MainWindowHandle;
        } catch (ArgumentException) {
            nativeGameId = 0;
            return;
        } catch (InvalidOperationException) {
            nativeGameId = 0;
            return;
        }
        if (target == IntPtr.Zero) return;
        if (GetForegroundWindow() != target) {
            // A launch must not take focus back from an app the user switched to.
            if (!window.IsActive || !SetForegroundWindow(target)) return;
            if (GetForegroundWindow() != target) return;
        }
        nativeGameId = 0;
        if (window.WindowState != WindowState.Minimized) {
            if (previousWindowState == null) previousWindowState = window.WindowState;
            window.WindowState = WindowState.Minimized;
        }
    }
    void RefreshProgress() {
        var view = progress.Snapshot();
        Status(view.Title, view.Detail);
        startupBar.Visibility = view.ShowBar ? Visibility.Visible : Visibility.Collapsed;
        startupBar.IsIndeterminate = view.ShowBar && view.Percent < 0;
        startupBar.Value = Math.Max(0, view.Percent);
    }
    string RuntimePath(int frames) {
#if REVIEWED_PROFILE
        string runtime = ReviewedRuntime.Value;
#elif REVIEWED_SHOP
        const string runtime = "context-hotkey-reviewed-shop-sdr";
#elif REVIEWED_VEHICLES
        const string runtime = "context-hotkey-reviewed-vehicles-sdr";
#elif REVIEWED_RADIO
        const string runtime = "context-hotkey-reviewed-radio-sdr";
#elif REVIEWED_MINIGAMES
        const string runtime = "context-hotkey-reviewed-minigames-sdr";
#elif REVIEWED_HOTKEYS
        const string runtime = "context-hotkey-reviewed-live-sdr";
#else
        const string runtime = "context-hotkey-arrow-hud-sdr";
#endif
        return Path.Combine(root, "runtime", runtime, frames == 4 ? "nvidia-mfg" : "nvidia");
    }
#if REVIEWED_PROFILE
    static readonly Lazy<XElement> ReviewedProfile = new Lazy<XElement>(() => {
        using (var stream = Assembly.GetExecutingAssembly().GetManifestResourceStream("ReviewedProfile.xml")) {
            if (stream == null) throw new InvalidDataException("缺少测试包的运行配置。");
            var settings = XElement.Load(stream);
            string runtime = (string)settings.Attribute("runtime") ?? "";
            if (settings.Name != "reviewed-package" || runtime.Length > 80 ||
                !System.Text.RegularExpressions.Regex.IsMatch(runtime, @"\Acontext-hotkey-reviewed-[a-z0-9]+(?:-[a-z0-9]+)*-sdr\z"))
                throw new InvalidDataException("测试包的运行目录无效。");
            ReviewedWheelHotkeys(settings);
            return settings;
        }
    });
    static readonly Lazy<string> ReviewedRuntime = new Lazy<string>(() => (string)ReviewedProfile.Value.Attribute("runtime"));
#endif
    internal static bool ReviewedWheelHotkeys(XElement settings) {
        string value = settings == null ? null : (string)settings.Attribute("wheel-hotkeys");
        if (value == null || value == "0") return false;
        if (value == "1") return true;
        throw new InvalidDataException("测试包的轮盘改键开关无效；wheel-hotkeys 只能为 0 或 1。");
    }
    void CheckRuntime(int frames) {
        var runtime = RuntimePath(frames);
        foreach (var file in frames == 4 ? new[] { "victory.exe", "dxgi.dll", "renodx-mfgunlock.addon64", "ReShade.ini" } : new[] { "victory.exe" })
            if (!File.Exists(Path.Combine(runtime, file))) throw new IOException("缺少运行组件：" + file);
        if (frames != 4 && File.Exists(Path.Combine(runtime, "dxgi.dll")))
            throw new IOException("原生模式的目录里存在 DXGI 插件，无法保证隔离。");
        var plugin = Path.Combine(Path.GetDirectoryName(runtime), "plugins", "victory-context-hotkey.dll");
        if (!File.Exists(plugin)) throw new IOException("缺少互动改键插件。");
        var sdk = Path.Combine(root, "runtime", "streamline");
        foreach (var name in new[] { "sl.interposer", "sl.common", "sl.dlss", "sl.dlss_g", "sl.reflex", "sl.pcl", "nvngx_dlss", "nvngx_dlssg" })
            if (!File.Exists(Path.Combine(sdk, name + ".dll"))) throw new IOException("缺少 NVIDIA 组件：" + name + ".dll");
    }
    internal static string PlayArguments(string game, int picture, int frames) {
        if (frames != 2 && frames != 4) throw new ArgumentOutOfRangeException("frames");
#if REVIEWED_PROFILE
        return PlayArguments(game, picture, frames, ReviewedProfile.Value);
#else
        return PlayArguments(game, picture, frames, null);
#endif
    }
    // The shared argument builder also lets smoke cases exercise profiles without replacing the embedded resource.
    internal static string PlayArguments(string game, int picture, int frames, XElement reviewedProfile) {
        if (frames != 2 && frames != 4) throw new ArgumentOutOfRangeException("frames");
        string resolution = picture == 0 ? " --res 1440" : picture == 1 ? " --res 1080to1440" : " --series-s";
        string fg = frames == 4 ? " --framegen 4 --fg-type dlss" : " --framegen 2 --fg-type auto";
#if REVIEWED_HOTKEYS || REVIEWED_MINIGAMES || REVIEWED_RADIO || REVIEWED_VEHICLES || REVIEWED_SHOP || REVIEWED_PROFILE
        const string reviewed = " --set VICTORY_NATIVE_REVIEWED_KEYS=1";
#else
        const string reviewed = "";
#endif
        return "play \"" + Path.Combine(game, GameExe) + "\"" + resolution + " --dlss " + Modes[picture] + fg +
            " --set VICTORY_DLSS_RR=0 --set VICTORY_MENU_ZH=1 --set VICTORY_PC_CONTROLS=1 --set VICTORY_NATIVE_HOT_KEYS=1 --set VICTORY_NATIVE_CONTEXT_PLUGIN=1" +
            " --set VICTORY_HDR=0 --set VICTORY_MOUSE_SENS=0.00045 --set VICTORY_NATIVE_CURSOR_CLIP=1" + reviewed +
            (ReviewedWheelHotkeys(reviewedProfile) ? " --set VICTORY_NATIVE_WHEEL_KEYS=1" : "");
    }
    internal ProcessStartInfo BroadsideCommand(string game, string args, int frames) {
        var runtime = RuntimePath(frames);
        var p = new ProcessStartInfo(Path.Combine(runtime, "victory.exe"),args) {
            WorkingDirectory=runtime, UseShellExecute=false, CreateNoWindow=true,
            RedirectStandardOutput=true, RedirectStandardError=true,
            StandardOutputEncoding=Encoding.UTF8, StandardErrorEncoding=Encoding.UTF8
        };
        var env=p.EnvironmentVariables;
        foreach (var k in env.Keys.Cast<string>().Where(k=>k.StartsWith("VICTORY_",StringComparison.OrdinalIgnoreCase)).ToArray()) env.Remove(k);
        env["VICTORY_CACHE_DIR"]=Path.Combine(Directory.GetParent(user).FullName,"Broadside-HDR-Panel-Zh","runtime-profile","cache");
        env["VICTORY_STREAMLINE_DIR"]=Path.Combine(root,"runtime","streamline");
        env["VICTORY_FIDELITYFX_DIR"] = Path.Combine(root, "runtime", "v2026.11.28.01", "nvidia", "fidelityfx");
        env["VICTORY_HOME"]=profile;
        env["VICTORY_DATA_DIR"]=sharedData; env["VICTORY_GAME_DIR"]=game;
        return p;
    }
    internal static void CopySaveTree(string from, string to) {
        if ((File.GetAttributes(from) & FileAttributes.ReparsePoint)!=0)
            throw new IOException("存档内含目录链接：" + from);
        Directory.CreateDirectory(to);
        foreach (var entry in new DirectoryInfo(from).EnumerateFileSystemInfos()) {
            if ((entry.Attributes & FileAttributes.ReparsePoint)!=0) throw new IOException("存档内含目录链接：" + entry.Name);
            var dest=Path.Combine(to,entry.Name);
            if ((entry.Attributes & FileAttributes.Directory)!=0) CopySaveTree(entry.FullName,dest);
            else File.Copy(entry.FullName,dest);
        }
    }
    internal static void ApplySettings(string home, int picture, bool fullscreen, int frames) {
        Directory.CreateDirectory(home);
        var file = Path.Combine(home, "victory-settings.txt");
        bool seriesX = picture < 2;
        var values = new System.Collections.Generic.Dictionary<string,string> {
            { "VICTORY_FULLSCREEN", fullscreen ? "1" : "0" },
            { "VICTORY_MENU_CONSOLE", seriesX ? "series-x" : "series-s" },
            { "VICTORY_MENU_RES", picture == 1 ? "1080to1440" : "1440" },
            { "VICTORY_MENU_S_RES", seriesX ? "720" : Heights[picture] },
            { "VICTORY_MENU_DLSS", Modes[picture] },
            { "VICTORY_HDR", "0" },
            { "VICTORY_MENU_FRAMEGEN", frames.ToString(System.Globalization.CultureInfo.InvariantCulture) },
            { "VICTORY_MENU_FG_TYPE", frames == 4 ? "dlss" : "auto" },
            // The 4x folder supplies the existing ReShade add-on, not the runner's built-in downloader.
            { "VICTORY_MFG_UNLOCKER", "0" },
            { "VICTORY_FORCE_MFG_RTX40", "0" }
        };
        var lines = File.Exists(file) ? File.ReadAllLines(file) : new string[0];
        var kept = lines.Where(line => !values.ContainsKey(line.Split('=')[0].Trim()));
        var updated = kept.Concat(values.Select(pair => pair.Key + "=" + pair.Value));
        var temp = file + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try {
            File.WriteAllLines(temp, updated, new UTF8Encoding(false));
            if (File.Exists(file)) File.Replace(temp, file, null); else File.Move(temp, file);
        } finally { if (File.Exists(temp)) File.Delete(temp); }
    }
    void BroadsideSession(string game, int frames, bool fullscreen, int picture) {
        CheckRuntime(frames);
        ApplySettings(profile, picture, fullscreen, frames);
        string folder=Path.Combine(profile,"logs");
        Directory.CreateDirectory(folder);
        string path=Path.Combine(folder,"panel-"+DateTime.Now.ToString("yyyyMMdd-HHmmss-fff")+".log");
        using(var log=new StreamWriter(path,false,new UTF8Encoding(false))) {
            log.AutoFlush=true;
            string args = PlayArguments(game, picture, frames);
            log.WriteLine("互动改键插件：SDR，帧生成请求={0}×，多帧插件={1}", frames, frames == 4);
            log.WriteLine("鼠标：原生视角灵敏度 0.00045；游戏前台转视角时限制在窗口内。");
            log.WriteLine("存档位置：{0}", SaveDirectory);
            bool preload=false;
            bool clearShaders=false;
            int attempt = 1;
            while(true) {
                if (attempt > 1) progress.BeginAttempt(attempt, preload);
                log.WriteLine("[{0:HH:mm:ss}] 第 {1} 次启动{2}", DateTime.Now, attempt, preload ? "，预加载着色器" : "");
                var cmd=BroadsideCommand(game,args+(preload ? " --preload" : "")+
                    (clearShaders ? " --set VICTORY_CLEAR_SHADERS=1" : ""),frames);
                int rc=Run(cmd,log,progress.Observe,id => window.Dispatcher.Invoke(new Action(() => nativeGameId = id)));
                log.WriteLine("[{0:HH:mm:ss}] 第 {1} 次启动结束，退出码 {2}", DateTime.Now, attempt, rc);
                if(rc==0) break;
                if(attempt >= 8 || (rc!=75 && rc!=76 && rc!=77)) throw new IOException("VIctory 退出 ("+rc+")。日志 " + path);
                preload=rc==76;
                clearShaders=rc==77;
                attempt++;
            }
        }
    }
    async Task StartGame()
    {
        if(running) return;
        try {
            string game=GamePath(folder.Text);
            int frames = FramegenMode();
            if (IsGameRunning()) {
                Status("已有运行器在运行","请先退出当前游戏，再从面板启动。"); return;
            }
            bool fullscreen = borderless.IsChecked == true;
            int picture = PictureIndex();
            folder.Text=game; Save(); Busy(true);
            progress.BeginAttempt(1, false);
            RefreshProgress();
            refreshTimer.Start();
            await Task.Run(delegate { BroadsideSession(game,frames,fullscreen,picture); });
            Status("游戏已退出","存档和设置已保留在本机。");
        } catch(Exception e) {Status("启动未完成", e.Message);}
        finally {
            if (running) {
                nativeGameId = 0;
                if (previousWindowState.HasValue && window.WindowState == WindowState.Minimized)
                    window.WindowState = previousWindowState.Value;
                previousWindowState = null;
                refreshTimer.Stop();
                startupBar.IsIndeterminate = false;
                startupBar.Visibility = Visibility.Collapsed;
                Busy(false);
            }
        }
    }
}
