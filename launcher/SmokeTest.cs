using System;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Windows;
using System.Windows.Controls;
using System.Xml.Linq;

internal static class SmokeTest
{
    static void Check(bool ok, string message) {
        if (!ok) throw new InvalidOperationException(message);
    }

    [STAThread]
    public static int Main(string[] args) {
        try { return Test(args[0], args.Length > 1 ? args[1] : null); }
        catch (Exception ex) {
            for (var err = ex; err != null; err = err.InnerException)
                Console.Error.WriteLine("{0}: {1}", err.GetType().FullName, err.Message);
            return 1;
        }
    }

    static int Test(string work, string reviewedRuntime) {
        var launcher = new Launcher(work, Path.Combine(work, "Panel"));
        var field = typeof(Launcher).GetField("window", BindingFlags.Instance | BindingFlags.NonPublic);
        var window = (Window)field.GetValue(launcher);
        var frameControl = window.FindName("NvidiaMfg") as CheckBox;
        var layout = (FrameworkElement)window.Content;
        window.Content = null;
        layout.Measure(new Size(window.Width, window.Height));
        layout.Arrange(new Rect(0, 0, window.Width, window.Height));
        layout.UpdateLayout();
        Check(window.FindName("Hdr") == null, "No HDR control");
        Check(frameControl.IsChecked == false, "Default: 2x native frame generation");
        Check(frameControl != null && frameControl.ActualWidth > 100 && frameControl.ActualHeight >= 30, "MFG checkbox layout");
        Check(window.FindName("FrameGeneration") == null, "Remove the dropdown");
        Check(Launcher.MfgEnabled(XElement.Parse("<settings><framegen>4</framegen></settings>")), "Previous dropdown migration");
        Check(Launcher.MfgEnabled(XElement.Parse("<settings><nvidiaMfg>true</nvidiaMfg></settings>")), "Legacy checkbox migration");
        Check(!Launcher.MfgEnabled(XElement.Parse("<settings><nvidiaMfg>false</nvidiaMfg><framegen>4</framegen></settings>")), "Explicit checkbox takes precedence");
        string settings = Path.Combine(work, "profile");
        Directory.CreateDirectory(settings);
        var settingsFile = Path.Combine(settings, "victory-settings.txt");
        File.WriteAllText(settingsFile, "VICTORY_HDR=1\nVICTORY_HDR=1\nVICTORY_MENU_FRAMEGEN=6\nVICTORY_CUSTOM_SETTING=kept\nVICTORY_NATIVE_INTERACT_KEY=E\n");
        var game = Path.Combine(work, "Game With Spaces");
        int cases = 0;
        foreach (var frames in new[]{2, 4}) foreach (var picture in Enumerable.Range(0, 5)) {
            string cli = Launcher.PlayArguments(game, picture, frames);
            var command = launcher.BroadsideCommand(game, cli, frames);
            string folder = frames == 4 ? "nvidia-mfg" : "nvidia";
#if REVIEWED_PROFILE
            Check(!String.IsNullOrEmpty(reviewedRuntime), "Expected runtime must be supplied separately");
            Check(command.FileName == Path.Combine(work, "runtime", reviewedRuntime, folder, "victory.exe"), "Runtime selection");
            Check(cli.Contains("--set VICTORY_NATIVE_REVIEWED_KEYS=1"), "Retain trunk hot remapping");
#elif REVIEWED_SHOP
            Check(command.FileName == Path.Combine(work, "runtime", "context-hotkey-reviewed-shop-sdr", folder, "victory.exe"), "Runtime selection");
            Check(cli.Contains("--set VICTORY_NATIVE_REVIEWED_KEYS=1"), "Retain trunk hot remapping");
#elif REVIEWED_VEHICLES
            Check(command.FileName == Path.Combine(work, "runtime", "context-hotkey-reviewed-vehicles-sdr", folder, "victory.exe"), "Runtime selection");
            Check(cli.Contains("--set VICTORY_NATIVE_REVIEWED_KEYS=1"), "Retain trunk hot remapping");
#elif REVIEWED_RADIO
            Check(command.FileName == Path.Combine(work, "runtime", "context-hotkey-reviewed-radio-sdr", folder, "victory.exe"), "Runtime selection");
            Check(cli.Contains("--set VICTORY_NATIVE_REVIEWED_KEYS=1"), "Retain trunk hot remapping");
#elif REVIEWED_MINIGAMES
            Check(command.FileName == Path.Combine(work, "runtime", "context-hotkey-reviewed-minigames-sdr", folder, "victory.exe"), "Runtime selection");
            Check(cli.Contains("--set VICTORY_NATIVE_REVIEWED_KEYS=1"), "Retain trunk hot remapping");
#elif REVIEWED_HOTKEYS
            Check(command.FileName == Path.Combine(work, "runtime", "context-hotkey-reviewed-live-sdr", folder, "victory.exe"), "Runtime selection");
            Check(cli.Contains("--set VICTORY_NATIVE_REVIEWED_KEYS=1"), "Use the separate reviewed sources");
#else
            Check(command.FileName == Path.Combine(work, "runtime", "context-hotkey-arrow-hud-sdr", folder, "victory.exe"), "Runtime selection");
            Check(!cli.Contains("VICTORY_NATIVE_REVIEWED_KEYS"), "Keep the existing launch profile unchanged");
#endif
            Check(cli.Contains("--set VICTORY_MENU_ZH=1"), "Enable the localized F1 overlay");
            Check(cli.Contains("--set VICTORY_PC_CONTROLS=1 --set VICTORY_NATIVE_HOT_KEYS=1"), "Enable native hot remapping");
            Check(cli.Contains("--set VICTORY_NATIVE_CONTEXT_PLUGIN=1"), "Load the contextual hotkey plugin");
            Check(cli.Contains("--set VICTORY_MOUSE_SENS=0.00045 --set VICTORY_NATIVE_CURSOR_CLIP=1"), "In-game mouse sensitivity and foreground confinement");
            Check(command.WorkingDirectory == Path.GetDirectoryName(command.FileName), "Runtime working directory");
            Check(command.EnvironmentVariables["VICTORY_DATA_DIR"] == Path.Combine(work, "NVIDIA-2026.11.28.01", "data"), "Read the same saves as the old launcher");
            Check(cli.Contains("\"" + Path.Combine(game, Launcher.GameExe) + "\""), "Game path quoting");
            Check(cli.Contains("--set VICTORY_HDR=0") && !cli.Contains("--hdr") && !cli.Contains("VICTORY_HDR=1"), "Force SDR at launch");
            Check(command.EnvironmentVariables["VICTORY_FIDELITYFX_DIR"] == Path.Combine(work, "runtime", "v2026.11.28.01", "nvidia", "fidelityfx"), "Reuse the target package FidelityFX SDK");
            Check(command.EnvironmentVariables["VICTORY_STREAMLINE_DIR"] == Path.Combine(work, "runtime", "streamline"), "Reuse the target package Streamline SDK");
            string backend = frames == 4 ? "dlss" : "auto";
            Check(cli.Contains("--framegen " + frames + " --fg-type " + backend), "Framegen backend and DLL routing");
            Check(!cli.Contains("VICTORY_WARMUP_RESTART=0"), "Keep built-in preload enabled on cold starts");
            Check(cli.Contains(picture == 0 ? "--res 1440" : picture == 1 ? "--res 1080to1440" : "--series-s"), "Picture flag");
            Launcher.ApplySettings(settings, picture, false, frames);
            var lines = File.ReadAllLines(settingsFile);
            Check(lines.Count(line => line.StartsWith("VICTORY_HDR=")) == 1, "Remove duplicate HDR switches");
            Check(lines.Contains("VICTORY_HDR=0"), "Force SDR in the runtime profile");
            Check(lines.Contains("VICTORY_MENU_FRAMEGEN=" + frames), "Persist framegen independently");
            Check(lines.Contains("VICTORY_MENU_FG_TYPE=" + backend), "Persist the matching backend");
            Check(lines.Contains("VICTORY_MFG_UNLOCKER=0"), "Do not fetch a second MFG plugin");
            Check(lines.Contains("VICTORY_CUSTOM_SETTING=kept"), "Preserve unrelated settings");
            Check(lines.Contains("VICTORY_NATIVE_INTERACT_KEY=E"), "Preserve native key preferences");
            cases++;
        }
        Console.WriteLine("WPF layout and {0} launch/configuration cases passed; no game or driver session started.", cases);
        return 0;
    }
}
