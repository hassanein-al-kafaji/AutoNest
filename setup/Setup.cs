using System;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Windows.Forms;

internal static class SetupProgram
{
    internal static readonly string InstallDirectory = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        "Programs", "AutoNest");
    internal static readonly string Launcher = Path.Combine(InstallDirectory, "Auto Nest.exe");

    [STAThread]
    private static int Main(string[] args)
    {
        if (args.Length == 1 && args[0] == "--silent")
        {
            try { Install(); return 0; }
            catch (Exception) { return 1; }
        }

        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);
        using (var wizard = new SetupWizard())
            Application.Run(wizard);
        return 0;
    }

    internal static Stream Resource(string name)
    {
        return Assembly.GetExecutingAssembly().GetManifestResourceStream(name);
    }

    internal static void Install()
    {
        var lockPath = Path.Combine(InstallDirectory, "autonest-running.lock");
        if (File.Exists(lockPath))
        {
            // Fail before starting silent setup if an installed instance is open.
            using (File.Open(lockPath, FileMode.Open, FileAccess.ReadWrite, FileShare.None)) { }
        }

        var temp = Path.Combine(Path.GetTempPath(), "autonest-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(temp);
        var payload = Path.Combine(temp, "Setup.exe");
        try
        {
            using (var source = Resource("Installer"))
            using (var target = File.Open(payload, FileMode.CreateNew, FileAccess.Write))
                source.CopyTo(target);

            var start = new ProcessStartInfo(payload, "--silent --installto \"" + InstallDirectory + "\"")
            {
                UseShellExecute = false,
                CreateNoWindow = true,
                WorkingDirectory = temp
            };
            using (var process = Process.Start(start))
            {
                process.WaitForExit();
                if (process.ExitCode != 0 || !File.Exists(Launcher))
                    throw new InvalidOperationException("Velopack setup exit code: " + process.ExitCode);
            }
        }
        finally
        {
            try
            {
                File.Delete(payload);
                Directory.Delete(temp);
            }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
        }
    }

    internal static bool HasShortcut(Environment.SpecialFolder folder)
    {
        return File.Exists(ShortcutPath(folder));
    }

    internal static void SetShortcut(Environment.SpecialFolder folder, bool enabled)
    {
        var path = ShortcutPath(folder);
        var shellType = Type.GetTypeFromProgID("WScript.Shell", true);
        dynamic shell = Activator.CreateInstance(shellType);
        dynamic shortcut = shell.CreateShortcut(path);
        if (File.Exists(path) &&
            !string.Equals((string)shortcut.TargetPath, Launcher, StringComparison.OrdinalIgnoreCase))
            return;
        if (enabled)
        {
            shortcut.TargetPath = Launcher;
            shortcut.WorkingDirectory = InstallDirectory;
            shortcut.Description = "Auto Nest";
            shortcut.Save();
        }
        else
        {
            File.Delete(path);
        }
    }

    private static string ShortcutPath(Environment.SpecialFolder folder)
    {
        return Path.Combine(Environment.GetFolderPath(folder), "Auto Nest.lnk");
    }
}
