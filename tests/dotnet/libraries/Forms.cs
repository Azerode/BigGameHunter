// A small part of Windows Forms and of ASP.NET, with the same names. Only
// their declarations matter to the tests.
using System;
using System.ComponentModel;

namespace System.Windows.Forms
{
    [Flags]
    public enum Keys { None = 0, O = 79, S = 83, F1 = 112, Shift = 0x10000, Control = 0x20000 }

    public enum DockStyle { None, Top, Bottom, Left, Right, Fill }

    public class Control
    {
        public class ControlCollection { public virtual void Add(Control value) { } }
        public ControlCollection Controls { get { return null; } }
        public virtual string Text { get; set; }
        public DockStyle Dock { get; set; }
        public int TabIndex { get; set; }
        public event EventHandler Click { add { } remove { } }
        public event EventHandler TextChanged { add { } remove { } }
    }
    public class Form : Control { public event EventHandler Load { add { } remove { } } public void Close() { } }
    public class Button : Control { }
    public class Label : Control { }
    public class Panel : Control { }
    public class ListBox : Control
    {
        public class ObjectCollection { public void AddRange(object[] items) { } }
        public ObjectCollection Items { get { return null; } }
    }
    public class TextBox : Control { }
    public class Timer : Component { public event EventHandler Tick { add { } remove { } } }

    public class ToolStripItem : Component
    {
        public virtual string Text { get; set; }
        public event EventHandler Click { add { } remove { } }
    }
    public class ToolStripItemCollection
    {
        public ToolStripItem Add(string text, object image, EventHandler onClick) { return null; }
        public int Add(ToolStripItem value) { return 0; }
        public void AddRange(ToolStripItem[] all) { }
    }
    public class ToolStripMenuItem : ToolStripItem
    {
        public ToolStripMenuItem() { }
        public ToolStripMenuItem(string text, object image, EventHandler onClick, Keys keys) { }
        public ToolStripItemCollection DropDownItems { get { return null; } }
        public Keys ShortcutKeys { get; set; }
    }
    public class MenuStrip : Control { public ToolStripItemCollection Items { get { return null; } } }
}

namespace Microsoft.AspNetCore.Mvc
{
    public abstract class ControllerBase { }
    public class RouteAttribute : Attribute { public RouteAttribute(string template) { } }
    public class HttpGetAttribute : Attribute { public HttpGetAttribute() { } public HttpGetAttribute(string template) { } }
    public class NonActionAttribute : Attribute { }
}

namespace Microsoft.AspNetCore.Builder
{
    public class WebApplication { }
    public static class Endpoints { public static void MapPost(this WebApplication app, string pattern, Delegate handler) { } }
}
