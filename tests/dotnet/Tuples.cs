// Values that go together, with their names, and taken apart.
using System;
using System.Collections.Generic;
using System.Linq;
using System.Threading.Tasks;
class Point { public int X, Y; public Point(int x, int y) { X = x; Y = y; } public void Deconstruct(out int x, out int y) { x = X; y = Y; } }
class Shop {
    public (string name, int count) best;
    public List<(string key, double value)> rows = new List<(string key, double value)>();
    public (int low, int high) Range { get; set; }
    public Dictionary<string, (int a, int b)> map = new Dictionary<string, (int a, int b)>();
    public static (int min, int max) Limits(int[] all) { int min = int.MaxValue, max = int.MinValue; foreach (int x in all) { if (x < min) min = x; if (x > max) max = x; } return (min, max); }
    public (int, string) Plain(int n) { return (n, "n" + n); }
    public void Take((string first, string last) who, int n) { Console.WriteLine(who.first + who.last + n); best = (who.first, n); }
    public static async Task<(bool ok, string text)> Ask(int n) { await Task.Yield(); return (n > 2, "t" + n); }
    public static void Out(out (int left, int right) p) { p = (1, 2); }
}
class P {
    static void Swap(int[] a, int i, int j) { (a[i], a[j]) = (a[j], a[i]); }
    static int Fib(int n) { int a = 0, b = 1; for (int i = 0; i < n; i++) (a, b) = (b, a + b); return a; }
    static void Parts(int[] all) { var (min, max) = Shop.Limits(all); Console.WriteLine(min + max); Console.WriteLine(max); }
    static void Named(int[] all) { var r = Shop.Limits(all); Console.WriteLine(r.min + " " + r.max); }
    static void One(int[] all) { var (_, max) = Shop.Limits(all); Console.WriteLine(max); }
    static void Obj(Point p) { var (x, y) = p; Console.WriteLine(x + y); (int c, int d) = p; Console.WriteLine(c * d); }
    static void Each(Dictionary<string, int> d) { foreach (var (k, v) in d) Console.WriteLine(k + v); }
    static void Rows(Shop s) { foreach (var (key, value) in s.rows) Console.WriteLine(key + value); foreach (var row in s.rows) Console.WriteLine(row.key + row.value); }
    static bool Same((int a, int b) x, (int a, int b) y) { return x == y; }
    static async Task Later() { var (ok, text) = await Shop.Ask(3); Console.WriteLine(ok + text); var r = await Shop.Ask(1); Console.WriteLine(r.ok + r.text); }
    static void Local() { (int w, string t) p = (4, "z"); p.w++; Console.WriteLine(p.w + p.t); var q = (x: 1, y: 2); q.x += q.y; Console.WriteLine(q); }
    static void Linq(string[] a) { var all = a.Select((s, i) => (text: s, at: i)).Where(p => p.at > 0).ToList(); foreach (var p in all) Console.WriteLine(p.text + p.at); }
    static (int a, (string b, long c) d) Nested() { return (1, ("q", 2L)); }
    static void Set(Point p, Shop s) { (p.X, p.Y) = (p.Y, p.X); (s.best.name, _) = ("w", 1); int z; (z, p.X) = Shop.Limits(new[] { 5, 6 }); Console.WriteLine(z + p.X); }
    static void Main() {
        var s = new Shop(); s.rows.Add(("a", 1.5)); s.rows.Add(("b", 2)); s.Range = (3, 4); s.map["q"] = (8, 9);
        Console.WriteLine(s.Range.low + s.Range.high + s.map["q"].a + s.map["q"].b);
        s.Take(("x", "y"), 5); Console.WriteLine(s.best.name + s.best.count);
        int[] all = { 4, 1, 9 }; Swap(all, 0, 2); Console.WriteLine(all[0]); Console.WriteLine(Fib(10)); Parts(all); Named(all); One(all);
        var p = new Point(2, 7); Obj(p); Each(new Dictionary<string, int> { { "k", 1 }, { "l", 2 } }); Rows(s); Console.WriteLine(Same((1, 2), (1, 2)));
        Later().Wait(); Local(); Linq(new[] { "u", "v", "w" }); var n = Nested(); Console.WriteLine(n.d.b + n.d.c + n.a); Set(p, s); Console.WriteLine(s.best.name + p.X + p.Y);
        Shop.Out(out var o); Console.WriteLine(o.left + o.right); Console.WriteLine(s.Plain(3).Item2);
    }
}
