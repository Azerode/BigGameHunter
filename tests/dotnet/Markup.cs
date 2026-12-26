// A window whose description is in a file. What the compiler of XAML writes is
// at the end.
using System;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Markup;

namespace Notes
{
    public class MainWindow : Window, IComponentConnector, IStyleConnector
    {
        public MainWindow() { InitializeComponent(); more.Click += OnMore; }

        void OnLoaded(object s, RoutedEventArgs e) { Console.WriteLine("ready"); }
        void OnOpen(object s, RoutedEventArgs e) { text.Text = "open"; }
        void OnMore(object s, RoutedEventArgs e) { text.Text = "more"; }
        void OnRow(object s, RoutedEventArgs e) { text.Text = "row"; }

        internal Button more;
        internal TextBox text;
        bool _contentLoaded;

        public void InitializeComponent()
        {
            if (_contentLoaded) return;
            _contentLoaded = true;
        }

        void IComponentConnector.Connect(int connectionId, object target)
        {
            switch (connectionId)
            {
                case 1: ((MainWindow)target).Loaded += new RoutedEventHandler(OnLoaded); return;
                case 2: ((MenuItem)target).Click += new RoutedEventHandler(OnOpen); return;
                case 3: more = (Button)target; return;
                case 4: text = (TextBox)target; text.Loaded += new RoutedEventHandler(OnLoaded); return;
            }
            _contentLoaded = true;
        }

        void IStyleConnector.Connect(int connectionId, object target)
        {
            if (connectionId == 5)
            {
                var setter = new EventSetter();
                setter.Event = Button.ClickEvent;
                setter.Handler = new RoutedEventHandler(OnRow);
                ((Style)target).Setters.Add(setter);
            }
        }
    }

    static class Program { static void Main() { new MainWindow(); } }
}
