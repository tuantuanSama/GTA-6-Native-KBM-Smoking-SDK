using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Text.RegularExpressions;

internal static class SaveReplacement
{
    internal const string TitleId = "7952987A";
    const string Player = "0009000000000001";
    const string Scid = "00000000-0000-0000-0000-00007952987a";
    const string Pending = "import-pending";
    const long MaxBytes = 1L << 30;
    static readonly Regex Container = new Regex(@"^[^~]+~[0-9a-fA-F]{16}$");
    static readonly Regex ReservedName = new Regex(@"^(CON|PRN|AUX|NUL|COM[1-9¹²³]|LPT[1-9¹²³])$",
        RegexOptions.IgnoreCase | RegexOptions.CultureInvariant);
    static readonly string[] Parts = { "saves", "storage" };

    static bool EqualsName(string a, string b) {
        return String.Equals(a, b, StringComparison.OrdinalIgnoreCase);
    }

    static bool Settings(string name) {
        return name.StartsWith("SettingsProfileSettings", StringComparison.OrdinalIgnoreCase);
    }

    static string[] SavePath(string name) {
        string file = name.Replace('\\', '/');
        if (file.StartsWith("/", StringComparison.Ordinal))
            throw new InvalidDataException("ZIP 中包含绝对路径。");
        var path = file.TrimEnd('/').Split('/');
        foreach (string segment in path) {
            if (segment.Length == 0 || segment == "." || segment == ".." ||
                segment.EndsWith(".", StringComparison.Ordinal) || segment.EndsWith(" ", StringComparison.Ordinal) ||
                segment.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0 || ReservedName.IsMatch(segment.Split('.')[0].TrimEnd()))
                throw new InvalidDataException("ZIP 中包含无效路径：" + name);
        }
        if (path.Any(Settings)) return null;
        int root = Array.FindIndex(path, 0, Math.Min(2, path.Length), p => Parts.Any(part => EqualsName(part, p)));
        if (root >= 0) {
            var placed = path.Skip(root).ToArray();
            placed[0] = Parts.First(p => EqualsName(p, placed[0]));
            if (placed.Length > 1 && placed[0] == "storage" && EqualsName(placed[1], "settings")) return null;
            return placed;
        }
        int inside = Array.FindIndex(path, 0, Math.Min(3, path.Length),
            p => EqualsName(Player, p) || EqualsName(Scid, p) || Container.IsMatch(p));
        if (inside < 0) return null;
        var prefix = new List<string> { "saves" };
        if (!EqualsName(path[inside], Player)) {
            prefix.Add(Player);
            if (!EqualsName(path[inside], Scid)) prefix.Add(Scid);
        }
        return prefix.Concat(path.Skip(inside)).ToArray();
    }

    static void Extract(string zip, string staging) {
        bool foundSave = false;
        long total = 0;
        using (var archive = ZipFile.OpenRead(zip)) {
            if (archive.Entries.Count > 16384) throw new InvalidDataException("ZIP 中的文件过多。");
            foreach (var item in archive.Entries) {
                var relative = SavePath(item.FullName);
                if (relative == null) continue;
                string output = Path.Combine(staging, Path.Combine(relative));
                if (item.Name.Length == 0 || item.FullName.EndsWith("\\", StringComparison.Ordinal)) {
                    Directory.CreateDirectory(output);
                    continue;
                }
                if (item.Length < 0 || item.Length > MaxBytes - total)
                    throw new InvalidDataException("解压后的存档超过 1 GB。");
                total += item.Length;
                Directory.CreateDirectory(Path.GetDirectoryName(output));
                using (var input = item.Open())
                using (var dest = new FileStream(output, FileMode.CreateNew)) {
                    var buffer = new byte[81920];
                    long remaining = item.Length;
                    while (remaining > 0) {
                        int count = input.Read(buffer, 0, (int)Math.Min(buffer.Length, remaining));
                        if (count == 0) throw new InvalidDataException("存档 ZIP 不完整。");
                        dest.Write(buffer, 0, count);
                        remaining -= count;
                    }
                    if (input.ReadByte() != -1) throw new InvalidDataException("存档 ZIP 的文件大小有误。");
                }
                if (item.Length > 0 && relative.Length >= 5 && relative[0] == "saves" &&
                    EqualsName(relative[1], Player) && EqualsName(relative[2], Scid) && Container.IsMatch(relative[3]))
                    foundSave = true;
            }
        }
        if (!foundSave) throw new InvalidDataException("ZIP 中没有找到有效的 GTA VI 存档容器。");
    }

    static void CheckRegular(FileSystemInfo entry) {
        if ((entry.Attributes & FileAttributes.ReparsePoint) != 0)
            throw new IOException("存档位置包含目录链接：" + entry.FullName);
    }

    static void ArchiveTree(ZipArchive archive, DirectoryInfo source, string prefix) {
        CheckRegular(source);
        archive.CreateEntry(prefix + "/");
        foreach (var entry in source.EnumerateFileSystemInfos()) {
            CheckRegular(entry);
            var directory = entry as DirectoryInfo;
            string name = prefix + "/" + entry.Name;
            if (directory != null) ArchiveTree(archive, directory, name);
            else archive.CreateEntryFromFile(entry.FullName, name, CompressionLevel.Fastest);
        }
    }

    static void CopySettings(string current, string incoming) {
        var source = new DirectoryInfo(Path.Combine(current, Player, Scid));
        if (!source.Exists) return;
        CheckRegular(new DirectoryInfo(current));
        CheckRegular(source.Parent);
        CheckRegular(source);
        foreach (var settings in source.EnumerateDirectories().Where(entry => Settings(entry.Name))) {
            string relative = Path.Combine(Player, Scid, settings.Name);
            Launcher.CopySaveTree(settings.FullName, Path.Combine(incoming, relative));
        }
    }

    internal static string Replace(string zip, string title, Action requireGameClosed) {
        requireGameClosed();
        title = Path.GetFullPath(title);
        string id = DateTime.Now.ToString("yyyyMMdd-HHmmss") + "-" + Guid.NewGuid().ToString("N").Substring(0, 8);
        Directory.CreateDirectory(title);
        CheckRegular(new DirectoryInfo(title));
        string staging = Directory.CreateDirectory(Path.Combine(title, ".replace-" + id)).FullName;
        string incoming = Directory.CreateDirectory(Path.Combine(staging, "incoming")).FullName;
        string previous = Directory.CreateDirectory(Path.Combine(staging, "previous")).FullName;
        string backup = null;
        bool keepStage = false;
        var installed = new List<string>();
        var displaced = new List<string>();
        try {
            Extract(zip, incoming);
            var replace = Parts.Where(part => Directory.Exists(Path.Combine(incoming, part))).ToArray();
            var existing = Parts.Where(part => Directory.Exists(Path.Combine(title, part))).ToArray();
            string backups = Path.Combine(title, "save-backups");
            if (existing.Length > 0) {
                CheckRegular(Directory.CreateDirectory(backups));
                backup = Path.Combine(backups, "替换前-" + id + ".zip");
                string tempBackup = Path.Combine(staging, "backup.zip");
                using (var archive = ZipFile.Open(tempBackup, ZipArchiveMode.Create)) {
                    foreach (string part in existing)
                        ArchiveTree(archive, new DirectoryInfo(Path.Combine(title, part)), part);
                }
                File.Move(tempBackup, backup);
            }
            CopySettings(Path.Combine(title, "saves"), Path.Combine(incoming, "saves"));
            string storageSettings = Path.Combine(title, "storage", "settings");
            if (replace.Contains("storage") && Directory.Exists(storageSettings))
                Launcher.CopySaveTree(storageSettings, Path.Combine(incoming, "storage", "settings"));
            requireGameClosed();

            try {
                foreach (string part in replace.Concat(new[] { Pending })) {
                    string current = Path.Combine(title, part);
                    if (!Directory.Exists(current)) continue;
                    CheckRegular(new DirectoryInfo(current));
                    Directory.Move(current, Path.Combine(previous, part));
                    displaced.Add(part);
                }
                foreach (string part in replace) {
                    Directory.Move(Path.Combine(incoming, part), Path.Combine(title, part));
                    installed.Add(part);
                }
                if (displaced.Contains(Pending)) {
                    CheckRegular(Directory.CreateDirectory(backups));
                    Directory.Move(Path.Combine(previous, Pending), Path.Combine(backups, "待导入-" + id));
                }
            } catch {
                try {
                    foreach (string part in installed)
                        Directory.Move(Path.Combine(title, part), Path.Combine(incoming, part));
                    foreach (string part in displaced)
                        Directory.Move(Path.Combine(previous, part), Path.Combine(title, part));
                } catch (Exception restoreError) {
                    keepStage = true;
                    throw new IOException("恢复未完成，原始文件保留在 " + previous, restoreError);
                }
                throw;
            }
            return backup;
        } finally {
            // The temporary directory is created under the selected title and never
            // contains links from the zip. Keep it if recovery needs its contents.
            if (!keepStage && staging.StartsWith(title.TrimEnd(Path.DirectorySeparatorChar) +
                Path.DirectorySeparatorChar + ".replace-", StringComparison.OrdinalIgnoreCase)) {
                try { Directory.Delete(staging, true); }
                catch (IOException) { }
                catch (UnauthorizedAccessException) { }
            }
        }
    }
}
