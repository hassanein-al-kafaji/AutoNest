using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Windows.Forms;
using Microsoft.Win32;

internal sealed class WizardTheme
{
    internal readonly Color Background, Rail, Raised, Line, Text, Muted, Accent, OnAccent, Selected, Alert;

    private WizardTheme(bool light)
    {
        Background = light ? Color.FromArgb(252, 254, 255) : Color.FromArgb(17, 24, 32);
        Rail = light ? Color.FromArgb(235, 241, 246) : Color.FromArgb(13, 20, 28);
        Raised = light ? Color.FromArgb(239, 245, 250) : Color.FromArgb(25, 35, 46);
        Line = light ? Color.FromArgb(194, 208, 220) : Color.FromArgb(49, 65, 81);
        Text = light ? Color.FromArgb(24, 44, 63) : Color.FromArgb(236, 243, 248);
        Muted = light ? Color.FromArgb(76, 100, 119) : Color.FromArgb(166, 186, 204);
        Accent = light ? Color.FromArgb(14, 111, 96) : Color.FromArgb(101, 226, 204);
        OnAccent = light ? Color.White : Color.FromArgb(9, 41, 36);
        Selected = light ? Color.FromArgb(217, 244, 236) : Color.FromArgb(29, 66, 65);
        Alert = light ? Color.FromArgb(161, 56, 51) : Color.FromArgb(255, 167, 159);
    }

    internal static WizardTheme ForWindows()
    {
        const string key = @"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
        try { return new WizardTheme(Equals(Registry.GetValue(key, "AppsUseLightTheme", 0), 1)); }
        catch (System.Security.SecurityException) { return new WizardTheme(false); }
        catch (UnauthorizedAccessException) { return new WizardTheme(false); }
    }
}

internal static class WizardPaint
{
    internal static GraphicsPath Path(RectangleF bounds, float radius)
    {
        float diameter = Math.Min(radius * 2, Math.Min(bounds.Width, bounds.Height));
        var path = new GraphicsPath();
        path.AddArc(bounds.Left, bounds.Top, diameter, diameter, 180, 90);
        path.AddArc(bounds.Right - diameter, bounds.Top, diameter, diameter, 270, 90);
        path.AddArc(bounds.Right - diameter, bounds.Bottom - diameter, diameter, diameter, 0, 90);
        path.AddArc(bounds.Left, bounds.Bottom - diameter, diameter, diameter, 90, 90);
        path.CloseFigure();
        return path;
    }

    internal static void Round(Graphics graphics, RectangleF bounds, float radius, Color fill, Color? outline)
    {
        graphics.SmoothingMode = SmoothingMode.AntiAlias;
        using (var shape = Path(bounds, radius))
        {
            using (var brush = new SolidBrush(fill)) graphics.FillPath(brush, shape);
            if (outline.HasValue)
            {
                using (var pen = new Pen(outline.Value)) graphics.DrawPath(pen, shape);
            }
        }
    }

    internal static void Tick(Graphics graphics, Rectangle bounds, Color color)
    {
        var points = new[]
        {
            new PointF(bounds.X + bounds.Width * .29f, bounds.Y + bounds.Height * .52f),
            new PointF(bounds.X + bounds.Width * .44f, bounds.Y + bounds.Height * .65f),
            new PointF(bounds.X + bounds.Width * .72f, bounds.Y + bounds.Height * .35f)
        };
        graphics.SmoothingMode = SmoothingMode.AntiAlias;
        using (var pen = new Pen(color, Math.Max(1.8f, bounds.Width * .07f))
        {
            StartCap = LineCap.Round, EndCap = LineCap.Round, LineJoin = LineJoin.Round
        })
            graphics.DrawLines(pen, points);
    }

    internal static TextFormatFlags Alignment(bool arabic)
    {
        return arabic ? TextFormatFlags.Right | TextFormatFlags.RightToLeft : TextFormatFlags.Left;
    }
}

internal sealed class WizardLabel : Label
{
    internal bool Arabic;

    protected override void OnPaint(PaintEventArgs e)
    {
        TextRenderer.DrawText(e.Graphics, Text, Font, ClientRectangle, ForeColor,
            WizardPaint.Alignment(Arabic) | TextFormatFlags.WordBreak | TextFormatFlags.VerticalCenter |
            TextFormatFlags.NoPadding | TextFormatFlags.NoPrefix);
    }
}

internal sealed class WizardButton : Button
{
    private readonly WizardTheme theme;
    private readonly bool primary;
    private readonly bool caption;
    private bool hover;

    internal WizardButton(WizardTheme theme, bool primary, bool caption)
    {
        this.theme = theme;
        this.primary = primary;
        this.caption = caption;
        FlatStyle = FlatStyle.Flat;
        UseVisualStyleBackColor = false;
        Cursor = Cursors.Hand;
        SetStyle(ControlStyles.UserPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.AllPaintingInWmPaint, true);
    }

    protected override void OnMouseEnter(EventArgs e) { base.OnMouseEnter(e); hover = true; Invalidate(); }
    protected override void OnMouseLeave(EventArgs e) { base.OnMouseLeave(e); hover = false; Invalidate(); }

    protected override void OnPaint(PaintEventArgs e)
    {
        e.Graphics.Clear(Parent.BackColor);
        Color ink = Enabled ? theme.Text : theme.Muted;
        bool focused = Focused && ShowFocusCues;
        if (caption)
        {
            if (hover && Enabled)
                WizardPaint.Round(e.Graphics, new Rectangle(3, 2, Width - 6, Height - 4), 6, theme.Raised, null);
        }
        else
        {
            bool highlighted = primary && Enabled;
            Color fill = highlighted ? theme.Accent : hover && Enabled ? theme.Selected : theme.Raised;
            Color line = highlighted || focused || (hover && Enabled) ? theme.Accent : theme.Line;
            var bounds = new Rectangle(0, 0, Width - 1, Height - 1);
            WizardPaint.Round(e.Graphics, bounds, 11, fill, line);
            if (highlighted) ink = theme.OnAccent;
            if (focused && highlighted)
                ControlPaint.DrawFocusRectangle(e.Graphics, Rectangle.Inflate(bounds, -5, -5), ink, fill);
        }
        TextRenderer.DrawText(e.Graphics, Text, Font, ClientRectangle, ink,
            TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.NoPrefix |
            TextFormatFlags.NoPadding);
    }
}

internal sealed class WizardCheckBox : CheckBox
{
    private readonly WizardTheme theme;
    private readonly bool arabic;

    internal WizardCheckBox(WizardTheme theme, bool arabic)
    {
        this.theme = theme;
        this.arabic = arabic;
        AutoSize = false;
        Cursor = Cursors.Hand;
        SetStyle(ControlStyles.UserPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.AllPaintingInWmPaint, true);
    }

    protected override void OnPaint(PaintEventArgs e)
    {
        e.Graphics.Clear(Parent.BackColor);
        var box = new Rectangle(arabic ? Width - 24 : 1, (Height - 22) / 2, 22, 22);
        WizardPaint.Round(e.Graphics, box, 5, Checked ? theme.Accent : theme.Raised,
            Checked ? theme.Accent : theme.Line);
        if (Checked) WizardPaint.Tick(e.Graphics, box, theme.OnAccent);
        if (Focused && ShowFocusCues)
            ControlPaint.DrawFocusRectangle(e.Graphics, Rectangle.Inflate(box, 3, 3), theme.Text, Parent.BackColor);
        var caption = new Rectangle(arabic ? 0 : 37, 0, Width - 37, Height);
        TextRenderer.DrawText(e.Graphics, Text, Font, caption, theme.Text,
            WizardPaint.Alignment(arabic) | TextFormatFlags.VerticalCenter | TextFormatFlags.NoPrefix |
            TextFormatFlags.NoPadding);
    }
}
