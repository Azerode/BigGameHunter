// A small part of WPF, with the same names. Only the declarations matter.
using System;

namespace System.Windows
{
    public class RoutedEvent { }
    public class RoutedEventArgs : EventArgs { }
    public delegate void RoutedEventHandler(object sender, RoutedEventArgs e);
    public class FrameworkElement { public event RoutedEventHandler Loaded { add { } remove { } } }
    public class Window : FrameworkElement { public string Title { get; set; } }
    public class SetterBase { }
    public class SetterBaseCollection { public void Add(SetterBase setter) { } }
    public class EventSetter : SetterBase { public RoutedEvent Event { get; set; } public Delegate Handler { get; set; } }
    public class Style { public SetterBaseCollection Setters { get { return null; } } }
}

namespace System.Windows.Controls
{
    public class Button : FrameworkElement
    {
        public static readonly RoutedEvent ClickEvent = null;
        public event RoutedEventHandler Click { add { } remove { } }
    }
    public class MenuItem : Button { }
    public class TextBox : FrameworkElement { public string Text { get; set; } }
}

namespace System.Windows.Markup
{
    public interface IComponentConnector { void Connect(int connectionId, object target); void InitializeComponent(); }
    public interface IStyleConnector { void Connect(int connectionId, object target); }
}
