// A program with a window, that also answers a web server.
using System;
using System.IO;
using System.Windows.Forms;
using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.Mvc;

namespace Notes
{
    class MainForm : Form
    {
        MenuStrip bar;
        ToolStripMenuItem file, open, save;
        Button go;
        Timer clock;
        TextBox text;

        public MainForm()
        {
            InitializeComponent();
            var extra = new Button { Text = "&More && more" };
            extra.Click += (s, e) => { Read(); Close(); };
            Controls.Add(extra);
            go.Click += delegate { Write(); };
        }

        void InitializeComponent()
        {
            bar = new MenuStrip();
            file = new ToolStripMenuItem();
            open = new ToolStripMenuItem();
            save = new ToolStripMenuItem("&Save", null, OnSave, Keys.Control | Keys.S);
            go = new Button();
            clock = new Timer();
            text = new TextBox();
            bar.Items.AddRange(new ToolStripItem[] { file });
            file.DropDownItems.AddRange(new ToolStripItem[] { open, save });
            file.DropDownItems.Add("E&xit", null, (s, e) => Close());
            file.Text = "&File";
            open.Text = "&Open...";
            open.ShortcutKeys = Keys.Control | Keys.O;
            open.Click += OnOpen;
            go.Text = "Go";
            go.Click += OnOpen;
            clock.Tick += OnTick;
            text.TextChanged += OnText;
            Load += OnLoaded;
            Text = "My notes";
            Controls.Add(bar);
        }

        void OnOpen(object s, EventArgs e) { Read(); }
        void OnSave(object s, EventArgs e) { Write(); }
        void OnTick(object s, EventArgs e) { Write(); }
        void OnText(object s, EventArgs e) { Text = text.Text; }
        void OnLoaded(object s, EventArgs e) { Read(); }
        void Read() { text.Text = File.ReadAllText(Place.Name); }
        void Write() { File.WriteAllText(Place.Name, text.Text); }
    }

    /// Its texts are in a file, for translators.
    class About : Form
    {
        Panel panel = new Panel();
        Label words = new Label();
        ListBox names = new ListBox();

        public About()
        {
            var resources = new System.ComponentModel.ComponentResourceManager(typeof(About));
            panel.Controls.Add(words);
            panel.Controls.Add(names);
            panel.Dock = DockStyle.Bottom;
            panel.TabIndex = 3;
            resources.ApplyResources(words, "words");
            names.Items.AddRange(new object[] { "one", "two" });
            resources.ApplyResources(this, "$this");
            Controls.Add(panel);
        }
    }

    static class Place { public static readonly string Name = Path.Combine(Path.GetTempPath(), "notes.txt"); }

    [Route("api/[controller]")]
    public class NotesController : ControllerBase
    {
        [HttpGet] public string All() { return "all"; }
        [HttpGet("{id}")] public string One(int id) { return "one" + id; }
        [NonAction] public string Help() { return ""; }
    }

    static class Program
    {
        static string Version() { return "1"; }

        static void Main()
        {
            new MainForm();
            new About();
            new WebApplication().MapPost("/version", new Func<string>(() => "v" + Version()));
        }
    }
}
