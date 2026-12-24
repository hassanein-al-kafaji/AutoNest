using System;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading.Tasks;
using System.Windows.Forms;

internal sealed class SetupWizard : Form
{
    private enum Step { Welcome, License, Options, Install, Finish }

    private const int WindowWidth = 820;
    private const int WindowHeight = 560;
    private const int TitleHeight = 40;
    private const int RailWidth = 250;
    private const int Gutter = 44;
    private const int ContentWidth = WindowWidth - RailWidth - Gutter * 2;
    private const int FooterTop = 479;
    private const int ButtonWidth = 110;
    private const int ButtonGap = 10;
    private const string Product = "Auto Nest";

    private readonly WizardTheme theme = WizardTheme.ForWindows();
    private readonly Font small = new Font("Segoe UI", 11f);
    private readonly Font bodyFont = new Font("Segoe UI", 13f);
    private readonly Font strong = new Font("Segoe UI Semibold", 13f);
    private readonly Font heading = new Font("Segoe UI Semibold", 21f);
    private readonly Font wordmark = new Font("Segoe UI Semibold", 27f);
    private readonly Panel title = new Panel();
    private readonly Panel rail = new Panel();
    private readonly Panel page = new Panel();
    private readonly Panel divider = new Panel();
    private readonly WizardLabel titleText = new WizardLabel();
    private readonly WizardButton dismiss;
    private readonly WizardButton minimize;
    private readonly WizardButton next;
    private readonly WizardButton back;
    private readonly WizardButton cancel;
    private readonly WizardButton language;
    private readonly Timer progressTimer = new Timer { Interval = 30 };
    private readonly string version;
    private Control progressBar;
    private int progressOffset;
    private Step step;
    private bool arabic = true;
    private bool accepted;
    private bool desktop = !File.Exists(SetupProgram.Launcher) ||
        SetupProgram.HasShortcut(Environment.SpecialFolder.DesktopDirectory);
    private bool startup = SetupProgram.HasShortcut(Environment.SpecialFolder.Startup);
    private bool launch = true;
    private bool installing;
    private bool failed;
    private bool shortcutFailed;

    internal SetupWizard()
    {
        using (var reader = new StreamReader(SetupProgram.Resource("Version")))
            version = reader.ReadToEnd().Trim();

        AutoScaleMode = AutoScaleMode.None;
        FormBorderStyle = FormBorderStyle.None;
        StartPosition = FormStartPosition.CenterScreen;
        ClientSize = new Size(WindowWidth, WindowHeight);
        BackColor = theme.Background;
        Font = bodyFont;
        Icon = Icon.ExtractAssociatedIcon(Application.ExecutablePath);
        DoubleBuffered = true;

        title.BackColor = theme.Background;
        title.MouseDown += DragWindow;
        titleText.MouseDown += DragWindow;
        title.Paint += delegate(object sender, PaintEventArgs e)
        {
            DrawMark(e.Graphics, new Rectangle(Mirror(14, 21, title.Width), 9, 21, 21));
        };
        dismiss = new WizardButton(theme, false, true) { Text = "×", Font = heading, TabStop = false };
        minimize = new WizardButton(theme, false, true) { Text = "−", Font = heading, TabStop = false };
        dismiss.Click += delegate { Close(); };
        minimize.Click += delegate { WindowState = FormWindowState.Minimized; };
        title.Controls.AddRange(new Control[] { titleText, dismiss, minimize });

        rail.BackColor = theme.Rail;
        divider.BackColor = theme.Line;
        page.BackColor = theme.Background;
        next = new WizardButton(theme, true, false) { Font = strong };
        back = new WizardButton(theme, false, false) { Font = strong };
        cancel = new WizardButton(theme, false, false) { Font = strong };
        language = new WizardButton(theme, false, false) { Font = strong };
        next.Click += Advance;
        back.Click += delegate { ShowStep(failed ? Step.Options : step - 1); };
        cancel.Click += delegate { Close(); };
        language.Click += delegate { arabic = !arabic; ShowStep(step); };
        progressTimer.Tick += delegate
        {
            progressOffset = (progressOffset + 4) % (ContentWidth + 120);
            if (progressBar != null) progressBar.Invalidate();
        };

        Controls.AddRange(new Control[] { title, rail, page, divider, language, back, next, cancel });
        AcceptButton = next;
        CancelButton = cancel;
        ShowStep(Step.Welcome);
    }

    protected override CreateParams CreateParams
    {
        get
        {
            const int systemMenu = 0x80000;
            const int minimizeBox = 0x20000;
            var parameters = base.CreateParams;
            parameters.Style |= systemMenu | minimizeBox;
            return parameters;
        }
    }

    protected override void OnPaint(PaintEventArgs e)
    {
        base.OnPaint(e);
        using (var pen = new Pen(theme.Line))
            e.Graphics.DrawRectangle(pen, 0, 0, ClientSize.Width - 1, ClientSize.Height - 1);
    }

    protected override void OnFormClosing(FormClosingEventArgs e)
    {
        if (installing) e.Cancel = true;
        base.OnFormClosing(e);
    }

    protected override void Dispose(bool disposing)
    {
        base.Dispose(disposing);
        if (!disposing) return;
        progressTimer.Dispose();
        small.Dispose();
        bodyFont.Dispose();
        strong.Dispose();
        heading.Dispose();
        wordmark.Dispose();
    }

    private string Local(string ar, string en) { return arabic ? ar : en; }

    private int Mirror(int leading, int width, int total)
    {
        return arabic ? total - leading - width : leading;
    }

    private void ShowStep(Step current)
    {
        SuspendLayout();
        step = current;
        if (step != Step.Install) failed = false;

        Text = Local("تثبيت Auto Nest", "Auto Nest Setup");
        title.SetBounds(1, 1, WindowWidth - 2, TitleHeight - 1);
        titleText.SetBounds(Mirror(45, 310, title.Width), 0, 310, title.Height);
        titleText.Text = Text;
        titleText.Font = bodyFont;
        titleText.ForeColor = theme.Text;
        titleText.Arabic = arabic;
        dismiss.SetBounds(Mirror(WindowWidth - 48, 46, WindowWidth), 0, 46, 37);
        minimize.SetBounds(Mirror(WindowWidth - 94, 46, WindowWidth), 0, 46, 37);
        dismiss.AccessibleName = Local("إغلاق", "Close");
        minimize.AccessibleName = Local("تصغير", "Minimize");
        dismiss.Enabled = !installing;
        title.Invalidate();

        rail.SetBounds(Mirror(1, RailWidth - 1, WindowWidth), TitleHeight,
            RailWidth - 1, WindowHeight - TitleHeight - 1);
        int contentX = arabic ? Gutter : RailWidth + Gutter;
        page.SetBounds(contentX, 74, ContentWidth, FooterTop - 84);
        divider.SetBounds(contentX, FooterTop, ContentWidth, 1);
        Clear(rail);
        Clear(page);
        progressBar = null;
        DrawSteps();

        switch (step)
        {
            case Step.Welcome: WelcomePage(); break;
            case Step.License: LicensePage(); break;
            case Step.Options: OptionsPage(); break;
            case Step.Install: InstallPage(); break;
            case Step.Finish: FinishPage(); break;
        }
        LayoutActions(contentX);
        ResumeLayout();
    }

    private void DrawSteps()
    {
        var stages = new[]
        {
            Local("الترحيب", "Welcome"), Local("الترخيص", "License"),
            Local("الخيارات", "Options"), Local("التثبيت", "Install"), Local("الانتهاء", "Finish")
        };
        var mark = new Control { Bounds = new Rectangle(Mirror(32, 68, rail.Width), 37, 68, 68) };
        mark.Paint += delegate(object sender, PaintEventArgs e)
        {
            DrawMark(e.Graphics, new Rectangle(0, 0, 68, 68));
        };
        rail.Controls.Add(mark);
        AddText(rail, Product, wordmark, theme.Text, 32, 115, 185, 47);
        AddText(rail, Local("الإصدار ", "Version ") + version, small, theme.Muted, 32, 163, 185, 27);

        for (int index = 0; index < stages.Length; index++)
        {
            int top = 220 + index * 46;
            var state = (Step)index;
            bool current = state == step;
            bool completed = state < step;
            var marker = new Control
            {
                Bounds = new Rectangle(Mirror(32, 30, rail.Width), top, 30, 44)
            };
            string number = (index + 1).ToString();
            bool link = index < stages.Length - 1;
            marker.Paint += delegate(object sender, PaintEventArgs e)
            {
                DrawStep(e.Graphics, number, current, completed, link);
            };
            rail.Controls.Add(marker);
            var label = AddText(rail, stages[index], current ? strong : bodyFont,
                current || completed ? theme.Text : theme.Muted, 80, top, 135, 29);
            if (current) label.AccessibleDescription = Local("الخطوة الحالية", "Current step");
        }
        AddText(rail, "Apache License 2.0", small, theme.Muted, 32, 469, 185, 33);
    }

    private void DrawStep(Graphics graphics, string number, bool current, bool completed, bool link)
    {
        graphics.SmoothingMode = SmoothingMode.AntiAlias;
        var circle = new Rectangle(1, 1, 27, 27);
        Color outline = current || completed ? theme.Accent : theme.Line;
        if (current)
        {
            using (var brush = new SolidBrush(theme.Accent)) graphics.FillEllipse(brush, circle);
        }
        else
        {
            using (var pen = new Pen(outline, 1.5f)) graphics.DrawEllipse(pen, circle);
        }
        if (completed)
            WizardPaint.Tick(graphics, circle, theme.Accent);
        else
            TextRenderer.DrawText(graphics, number, strong, circle, current ? theme.OnAccent : theme.Muted,
                TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.NoPadding);
        if (link)
        {
            using (var pen = new Pen(completed ? theme.Accent : theme.Line))
                graphics.DrawLine(pen, 14, 33, 14, 43);
        }
    }

    private void WelcomePage()
    {
        Heading(Local("مرحبًا بك في مثبّت Auto Nest", "Welcome to Auto Nest Setup"));
        AddText(page, Local("رتّب قطع القص على الألواح واستفد من مساحة المادة.",
            "Arrange cut parts on sheets and make better use of your material."),
            strong, theme.Text, 0, 57, ContentWidth, 45);
        string summary = File.Exists(SetupProgram.Launcher)
            ? Local("سيُثبّت الإصدار " + version + " مع الاحتفاظ بإعداداتك.",
                "Setup installs version " + version + " and keeps your settings.")
            : Local("سيُثبّت المعالج الإصدار " + version + " لحسابك على Windows دون صلاحيات مسؤول.",
                "Setup installs version " + version + " for your Windows account without administrator rights.");
        AddText(page, summary, bodyFont, theme.Muted, 0, 112, ContentWidth, 62);
        Bullet(Local("استيراد رسومات بصيغتي SVG و DXF", "Import SVG and DXF drawings"), 205);
        Bullet(Local("معاينة الترتيب وتصديره بصيغ SVG و DXF و PLT",
            "Preview layouts and export to SVG, DXF, or PLT"), 253);
        Bullet(Local("استقبال التحديثات تلقائيًا من GitHub",
            "Receive automatic updates from GitHub"), 301);
    }

    private void LicensePage()
    {
        Heading(Local("اتفاقية الترخيص", "License agreement"));
        AddText(page, Local("Auto Nest مفتوح المصدر بترخيص Apache-2.0. اقرأ النص الرسمي ثم وافق للمتابعة.",
            "Auto Nest is open source under Apache-2.0. Read the terms and accept them to continue."),
            bodyFont, theme.Muted, 0, 51, ContentWidth, 62);
        var card = AddCard(115, 216);
        string license;
        using (var reader = new StreamReader(SetupProgram.Resource("License")))
            license = reader.ReadToEnd().Replace("\r\n", "\n").Replace("\n", "\r\n");
        var text = new TextBox
        {
            Bounds = new Rectangle(12, 8, ContentWidth - 24, card.Height - 16),
            BorderStyle = BorderStyle.None, BackColor = theme.Raised, ForeColor = theme.Text,
            Font = small, Multiline = true, ReadOnly = true, ScrollBars = ScrollBars.Vertical,
            RightToLeft = RightToLeft.No, Text = license, ShortcutsEnabled = true,
            SelectionStart = 0, SelectionLength = 0
        };
        card.Controls.Add(text);
        AddCheck(Local("أوافق على شروط الترخيص", "I accept the license terms"), accepted, 345,
            value => { accepted = value; next.Enabled = value; });
    }

    private void OptionsPage()
    {
        Heading(Local("خيارات التثبيت", "Installation options"));
        AddText(page, Local("مكان التثبيت", "Installation folder"), strong, theme.Text, 0, 57, ContentWidth, 30);
        var card = AddCard(98, 45);
        card.Controls.Add(new TextBox
        {
            Bounds = new Rectangle(13, 11, ContentWidth - 26, 25), BorderStyle = BorderStyle.None,
            BackColor = theme.Raised, ForeColor = theme.Text, Font = small, ReadOnly = true,
            RightToLeft = RightToLeft.No, Text = SetupProgram.InstallDirectory
        });
        AddText(page, Local("يثبّت المعالج البرنامج لحسابك ويضيفه إلى قائمة ابدأ.",
            "Setup installs the app for your account and adds it to the Start menu."),
            bodyFont, theme.Muted, 0, 151, ContentWidth, 64);
        AddCheck(Local("إضافة اختصار على سطح المكتب", "Add a desktop shortcut"), desktop, 239,
            value => desktop = value);
        AddCheck(Local("تشغيل Auto Nest مع بدء Windows", "Start Auto Nest with Windows"), startup, 285,
            value => startup = value);
    }

    private void InstallPage()
    {
        Heading(failed ? Local("تعذّر التثبيت", "Installation failed")
            : Local("جارٍ تثبيت Auto Nest…", "Installing Auto Nest…"));
        AddText(page, failed
            ? Local("أغلق نوافذ Auto Nest ثم أعد المحاولة.", "Close any Auto Nest windows and try again.")
            : Local("جارٍ نسخ ملفات البرنامج وإعداد التثبيت.", "Copying files and setting up the application."),
            bodyFont, failed ? theme.Alert : theme.Muted, 0, 83, ContentWidth, 57);
        if (failed) return;
        progressBar = new Control { Bounds = new Rectangle(0, 148, ContentWidth, 12) };
        progressBar.AccessibleRole = AccessibleRole.ProgressBar;
        progressBar.AccessibleName = Local("جارٍ التثبيت", "Installation in progress");
        progressBar.Paint += delegate(object sender, PaintEventArgs e)
        {
            var track = new Rectangle(0, 0, ContentWidth, 12);
            var graphics = e.Graphics;
            WizardPaint.Round(graphics, track, 6, theme.Raised, null);
            int position = arabic ? ContentWidth - progressOffset : progressOffset - 120;
            using (var path = WizardPaint.Path(track, 6)) graphics.SetClip(path);
            WizardPaint.Round(graphics, new Rectangle(position, 0, 120, 12), 6, theme.Accent, null);
        };
        page.Controls.Add(progressBar);
    }

    private void FinishPage()
    {
        var badge = new Control { Bounds = new Rectangle(Mirror(0, 64, ContentWidth), 0, 64, 64) };
        badge.Paint += delegate(object sender, PaintEventArgs e)
        {
            e.Graphics.SmoothingMode = SmoothingMode.AntiAlias;
            var circle = new Rectangle(1, 1, 61, 61);
            using (var brush = new SolidBrush(theme.Accent)) e.Graphics.FillEllipse(brush, circle);
            WizardPaint.Tick(e.Graphics, circle, theme.OnAccent);
        };
        page.Controls.Add(badge);
        AddText(page, Local("تم تثبيت Auto Nest", "Auto Nest is installed"), heading, theme.Text,
            0, 86, ContentWidth, 46);
        string where = desktop && !shortcutFailed
            ? Local("تجد البرنامج في قائمة ابدأ وعلى سطح المكتب.",
                "Find Auto Nest in the Start menu and on your desktop.")
            : Local("يمكنك فتح البرنامج من قائمة ابدأ.", "Open Auto Nest from the Start menu.");
        AddText(page, where, bodyFont, theme.Muted, 0, 141, ContentWidth, 54);
        if (shortcutFailed)
            AddText(page, Local("تعذّر إعداد بعض الاختصارات الاختيارية.",
                "Some optional shortcuts could not be configured."),
                small, theme.Alert, 0, 195, ContentWidth, 44);
        AddCheck(Local("فتح Auto Nest الآن", "Launch Auto Nest now"), launch, 247,
            value => launch = value);
    }

    private void LayoutActions(int contentX)
    {
        language.Text = Local("English", "العربية");
        language.Visible = step < Step.Install;
        language.SetBounds(contentX + Mirror(0, ButtonWidth, ContentWidth), FooterTop + 19, ButtonWidth, 38);
        back.Text = Local("السابق", "Back");
        next.Text = step == Step.Options ? Local("تثبيت", "Install")
            : step == Step.Finish ? Local("إنهاء", "Finish") : Local("التالي", "Next");
        next.Enabled = step != Step.License || accepted;
        cancel.Text = failed ? Local("إغلاق", "Close") : Local("إلغاء", "Cancel");

        int trailing = 0;
        PlaceAction(cancel, step < Step.Install || failed, contentX, ref trailing);
        PlaceAction(next, step != Step.Install, contentX, ref trailing);
        PlaceAction(back, step == Step.License || step == Step.Options || failed, contentX, ref trailing);
    }

    private void PlaceAction(Button button, bool visible, int contentX, ref int trailing)
    {
        button.Visible = visible;
        if (!visible) return;
        int leading = ContentWidth - ButtonWidth - trailing;
        button.SetBounds(contentX + Mirror(leading, ButtonWidth, ContentWidth), FooterTop + 19, ButtonWidth, 38);
        trailing += ButtonWidth + ButtonGap;
    }

    private async void Advance(object sender, EventArgs e)
    {
        if (step == Step.Finish)
        {
            if (launch)
            {
                try { Process.Start(SetupProgram.Launcher); }
                catch (Exception)
                {
                    MessageBox.Show(this, Local("افتح Auto Nest من قائمة ابدأ.",
                        "Open Auto Nest from the Start menu."), Text);
                }
            }
            Close();
            return;
        }
        if (step == Step.Welcome || (step == Step.License && accepted))
        {
            ShowStep(step + 1);
            return;
        }
        if (step != Step.Options || installing) return;

        installing = true;
        progressOffset = 0;
        ShowStep(Step.Install);
        progressTimer.Start();
        try { await Task.Run((Action)SetupProgram.Install); }
        catch (Exception) { failed = true; }
        finally { progressTimer.Stop(); installing = false; }
        if (!failed)
        {
            ApplyShortcut(Environment.SpecialFolder.DesktopDirectory, desktop);
            ApplyShortcut(Environment.SpecialFolder.Startup, startup);
        }
        ShowStep(failed ? Step.Install : Step.Finish);
    }

    private void ApplyShortcut(Environment.SpecialFolder folder, bool enabled)
    {
        try { SetupProgram.SetShortcut(folder, enabled); }
        catch (Exception) { shortcutFailed = true; }
    }

    private void Heading(string text)
    {
        AddText(page, text, heading, theme.Text, 0, 0, ContentWidth, 48);
    }

    private void Bullet(string text, int y)
    {
        var dot = new Control { Bounds = new Rectangle(Mirror(1, 8, ContentWidth), y + 16, 8, 8) };
        dot.Paint += delegate(object sender, PaintEventArgs e)
        {
            e.Graphics.SmoothingMode = SmoothingMode.AntiAlias;
            using (var brush = new SolidBrush(theme.Accent)) e.Graphics.FillEllipse(brush, 0, 0, 8, 8);
        };
        page.Controls.Add(dot);
        AddText(page, text, bodyFont, theme.Text, 25, y, ContentWidth - 25, 41);
    }

    private WizardLabel AddText(Panel parent, string text, Font font, Color color,
        int leading, int y, int width, int height)
    {
        var label = new WizardLabel
        {
            Bounds = new Rectangle(Mirror(leading, width, parent.Width), y, width, height),
            Text = text, Font = font, ForeColor = color, Arabic = arabic
        };
        parent.Controls.Add(label);
        return label;
    }

    private Panel AddCard(int y, int height)
    {
        var panel = new Panel { Bounds = new Rectangle(0, y, ContentWidth, height) };
        panel.Paint += delegate(object sender, PaintEventArgs e)
        {
            WizardPaint.Round(e.Graphics, new Rectangle(0, 0, panel.Width - 1, panel.Height - 1),
                10, theme.Raised, theme.Line);
        };
        page.Controls.Add(panel);
        return panel;
    }

    private void AddCheck(string text, bool value, int y, Action<bool> change)
    {
        var check = new WizardCheckBox(theme, arabic)
        {
            Bounds = new Rectangle(0, y, ContentWidth, 36), Text = text, Checked = value
        };
        check.CheckedChanged += delegate { change(check.Checked); };
        page.Controls.Add(check);
    }

    private void DrawMark(Graphics graphics, Rectangle bounds)
    {
        WizardPaint.Round(graphics, bounds, bounds.Width * .24f, theme.Selected, null);
        float scale = bounds.Width / 29f;
        var tiles = new[] { new RectangleF(6, 7, 7, 15), new RectangleF(15, 7, 8, 6), new RectangleF(15, 15, 8, 7) };
        foreach (var tile in tiles)
        {
            var tileBounds = new RectangleF(bounds.X + tile.X * scale, bounds.Y + tile.Y * scale,
                tile.Width * scale, tile.Height * scale);
            WizardPaint.Round(graphics, tileBounds, 2 * scale, theme.Accent, null);
        }
    }

    private static void Clear(Panel panel)
    {
        while (panel.Controls.Count > 0) panel.Controls[0].Dispose();
    }

    private void DragWindow(object sender, MouseEventArgs e)
    {
        if (e.Button != MouseButtons.Left) return;
        const int nonClientLeftButtonDown = 0x00A1;
        const int caption = 2;
        ReleaseCapture();
        SendMessage(Handle, nonClientLeftButtonDown, (IntPtr)caption, IntPtr.Zero);
    }

    [DllImport("user32.dll")]
    private static extern bool ReleaseCapture();

    [DllImport("user32.dll")]
    private static extern IntPtr SendMessage(IntPtr window, int message, IntPtr parameter, IntPtr data);
}
