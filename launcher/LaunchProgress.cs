using System;
using System.Diagnostics;
using System.Text.RegularExpressions;

// The runner writes from two redirected streams. Only the UI timer reads snapshots.
internal sealed class LaunchProgress
{
    enum Phase { Starting, PreloadShaders, BuildPipelines, StorePipelines, Graphics, Loading, Warmup, Restart, Rendering }
    readonly object gate = new object();
    readonly Stopwatch clock = Stopwatch.StartNew();
    int attempt;
    string reason, note;
    Phase phase;
    long since, lastOutput, count, total;
    bool hasOutput, warmup;

    static readonly Regex planned = new Regex(@"^\d+ pipelines known, .*?; (\d+) to make,");
    static readonly Regex library = new Regex(@"^into the pipeline library: (\d+) pipelines ");
    static readonly Regex counted = new Regex(@"^(\d+) of (\d+)( in the library)?, [\d.]+ s$");
    static readonly Regex shaders = new Regex(@"^(\d+) shaders in the cache,");

    internal struct View {
        internal string Title, Detail;
        internal double Percent;
        internal bool ShowBar;
    }

    internal void BeginAttempt(int number, bool preload) {
        lock (gate) {
            reason = number == 1 ? "" : preload ? "着色器预加载" : phase == Phase.Restart ? "预热完成" : "重新启动";
            attempt = number;
            warmup = hasOutput = false;
            note = "";
            phase = preload ? Phase.PreloadShaders : Phase.Starting;
            since = lastOutput = clock.ElapsedMilliseconds;
            count = total = 0;
        }
    }

    void SetPhase(Phase next) {
        if (phase == next) return;
        phase = next;
        since = clock.ElapsedMilliseconds;
        count = total = 0;
    }

    // These counters are scoped to a single preload step in both runtime editions.
    void ReadPreload(string line) {
        if (line.StartsWith("Shaders preloaded in ", StringComparison.Ordinal) ||
            line.StartsWith("The preload ", StringComparison.Ordinal)) {
            note = line.StartsWith("Shaders", StringComparison.Ordinal) ? "着色器已预加载" : "预加载未完成，继续启动";
            SetPhase(warmup ? Phase.Warmup : Phase.Loading);
            return;
        }
        if (line.Length == 0 || (!Char.IsDigit(line[0]) && line[0] != 'i')) return;
        Match m = library.Match(line);
        if (m.Success) {
            SetPhase(Phase.StorePipelines);
            Int64.TryParse(m.Groups[1].Value, out total);
            return;
        }
        m = planned.Match(line);
        if (m.Success) {
            SetPhase(Phase.BuildPipelines);
            Int64.TryParse(m.Groups[1].Value, out total);
            return;
        }
        long parsed, maximum;
        if (phase == Phase.PreloadShaders) {
            m = shaders.Match(line);
            if (m.Success && Int64.TryParse(m.Groups[1].Value, out parsed)) count = Math.Max(count, parsed);
        } else {
            m = counted.Match(line);
            if (m.Success && m.Groups[3].Success == (phase == Phase.StorePipelines) &&
                Int64.TryParse(m.Groups[1].Value, out parsed) && Int64.TryParse(m.Groups[2].Value, out maximum) &&
                maximum > 0 && maximum == total && parsed <= maximum) count = Math.Max(count, parsed);
        }
    }

    internal void Observe(string line) {
        if (String.IsNullOrWhiteSpace(line)) return;
        lock (gate) {
            hasOutput = true;
            lastOutput = clock.ElapsedMilliseconds;
            if (line.Contains("optical flow presenter ready") || line.Contains("optical flow unavailable") || line.Contains("optical flow stopped")) {
                note = line.Contains("presenter ready") ? "光流组件已就绪" : "光流不可用，当前显示原始帧";
                SetPhase(Phase.Rendering);
                return;
            }
            if (line.IndexOf("first start of this victory.exe: warmed up", StringComparison.Ordinal) >= 0) {
                SetPhase(Phase.Restart);
                return;
            }
            if (phase == Phase.Restart) return;
            if (line.StartsWith("Preloading shaders:", StringComparison.Ordinal)) {
                SetPhase(Phase.PreloadShaders);
                return;
            }
            if (line.StartsWith("First start of this version of victory.exe:", StringComparison.Ordinal)) {
                warmup = true;
                if (phase != Phase.PreloadShaders && phase != Phase.BuildPipelines && phase != Phase.StorePipelines)
                    SetPhase(Phase.Warmup);
                return;
            }
            if (line.IndexOf("the warmed mark could not be written", StringComparison.Ordinal) >= 0) {
                warmup = false;
                note = "预热标记未能保存";
                SetPhase(Phase.Rendering);
                return;
            }
            if (phase == Phase.PreloadShaders || phase == Phase.BuildPipelines || phase == Phase.StorePipelines) {
                ReadPreload(line);
                return;
            }
            if (phase == Phase.Rendering || phase == Phase.Warmup) return;
            if (line.IndexOf(" fps, ", StringComparison.Ordinal) >= 0 && line.IndexOf(" ms/frame", StringComparison.Ordinal) >= 0) {
                SetPhase(Phase.Rendering);
            } else if (line.StartsWith("console ", StringComparison.Ordinal) || line.IndexOf("image mapped base=", StringComparison.Ordinal) >= 0) {
                SetPhase(Phase.Loading);
            } else if (phase == Phase.Starting && (line.StartsWith("Log: ", StringComparison.Ordinal) ||
                       line.IndexOf("Streamline loaded", StringComparison.Ordinal) >= 0)) {
                SetPhase(Phase.Graphics);
            }
        }
    }

    internal View Snapshot() {
        lock (gate) {
            string label;
            string info = note;
            switch (phase) {
                case Phase.PreloadShaders: label = "正在缓存着色器"; if (count > 0) info = "已缓存 " + count + " 个"; break;
                case Phase.BuildPipelines: label = "正在编译渲染管线"; break;
                case Phase.StorePipelines: label = "正在写入管线库"; break;
                case Phase.Graphics: label = "正在初始化图形"; break;
                case Phase.Loading: label = "正在加载游戏"; break;
                case Phase.Warmup: label = "首次启动预热"; info = "在标题画面按提示进入游戏"; break;
                case Phase.Restart: label = "预热完成，等待重新启动"; info = ""; break;
                case Phase.Rendering: label = "游戏正在渲染画面"; break;
                default: label = attempt > 1 ? "正在重新启动游戏" : "正在启动游戏"; break;
            }
            double percent = total > 0 ? (double)count / total * 100 : -1;
            if (percent >= 0) info = count + " / " + total + "（" + (int)percent + "%）";
            long now = clock.ElapsedMilliseconds;
            long quiet = (now - lastOutput) / 1000;
            string detail = "本阶段 " + (now - since) / 1000 + " 秒";
            if (!String.IsNullOrEmpty(info)) detail += " · " + info;
            if (quiet >= 5) detail += hasOutput ? " · " + quiet + " 秒无新日志" : " · 等待运行器输出";
            string prefix = "第 " + attempt + " 次启动";
            if (!String.IsNullOrEmpty(reason)) prefix += "（" + reason + "）";
            return new View { Title = prefix + " · " + label, Detail = detail, Percent = percent, ShowBar = phase != Phase.Rendering };
        }
    }
}
