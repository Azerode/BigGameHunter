using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;

// Objects made at once, copies of records, texts with values, several values
// together and results that a call gives back.

class Point { public int X { get; set; } public int Y; public string Name { get; set; } = "none"; public override string ToString() => X + "," + Y + "," + Name; }

class Line
{
    public Point From { get; set; } = new Point();
    public Point To { get; } = new Point();
    public List<int> Marks { get; } = new List<int>();
    public Dictionary<string, Point> Named = new Dictionary<string, Point>();
    public Line() { }
    public Line(string name) { From.Name = name; }
}

struct Size { public int W; public int H { get; set; } public readonly int Area => W * H; }

readonly struct Fixed { public int A { get; init; } public int B { get; init; } public override string ToString() => A + "/" + B; }

record Person(string Name, int Age) { public string Town { get; init; } = "?"; }

record struct Pair(int A, int B);

record Student(string Name, int Age, string Subject) : Person(Name, Age)
{
    public int Year = 1;
    public override string ToString() => $"{Name} studies {Subject}";
}

abstract record Shape { public string Label { get; init; } = ""; public abstract double Area(); }

sealed record Circle(double Radius) : Shape { public override double Area() => Radius * Radius * 3; }

record Box<T>(T Value) { public Box<U> Map<U>(Func<T, U> f) => new(f(Value)); }

readonly record struct Seconds(int Count)
{
    public Seconds(string text) : this(int.Parse(text)) { }
    public int Minutes => Count / 60;
}

static class Extensions
{
    public static string Twice(this string s) => s + s;
    public static string Twice(this string s, int times) => string.Concat(Enumerable.Repeat(s, times));
    public static R Total<T, R>(this IEnumerable<T> all, Func<T, R> f) where R : System.Numerics.INumber<R>
    {
        R sum = R.Zero;
        foreach (T t in all) sum += f(t);
        return sum;
    }
}

class Bag : IEnumerable<string>
{
    readonly List<string> all = new();
    public int Limit;
    public void Add(string s) => all.Add(s);
    public int Add(string s, int times) { for (int i = 0; i < times; i++) all.Add(s); return times; }
    public IEnumerator<string> GetEnumerator() => all.GetEnumerator();
    IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();
}

// It has a method with this name, but it is no list.
class Counter { public int N; public void Add(int n) => N += n; }

static class Program
{
    static string Show(Point p) => $"[{p}]";
    static int Area(Size s) => s.Area;

    static Line Full(int n) => new Line("start")
    {
        From = { X = n, Y = n + 1 },
        To = { X = 5, Name = "end" },
        Marks = { 1, 2, n },
        Named = { ["a"] = new Point { X = 1 }, ["b"] = new Point { Y = 2, Name = "b" } },
    };

    static Point Choose(bool big) => new Point { X = big ? 100 : 1, Name = big ? "big" : null };

    static Point Separate()
    {
        var p = new Point { X = 1 };
        Console.WriteLine(p);
        p.Y = 7;
        return p;
    }

    static List<List<int>> Lists(int n) => new List<List<int>> { new List<int> { 1, n }, new List<int>(), new List<int>(4) { n * 2 } };

    static Dictionary<string, int> Map() => new Dictionary<string, int> { { "one", 1 }, { "two", 2 } };

    static Bag Words() => new Bag { "a", { "b", 3 }, "c" };

    static int Count() { var c = new Counter(); c.Add(1); c.Add(2); return c.N; }

    static Size Double(Size s) { s.W *= 2; s.H *= 2; return s; }

    static string Text(int n, double d, string s, object o, DateTime? at) =>
        $"n={n} d={d:F2} s={s,8}|{o,-6}| {{braces}} {(n > 3 ? "many" : "few")} \"{n:X4}\" {at?.Year}";

    static string Fixed3(double d) => string.Create(CultureInfo.InvariantCulture, $"{d:0.000}!");

    static string Built(string name, int n)
    {
        var sb = new System.Text.StringBuilder();
        sb.Append($"<{name}>").Append($"{n:X}{name,-5}|");
        sb.AppendLine(CultureInfo.InvariantCulture, $"{n / 2.0}");
        return sb.ToString();
    }

    static (int, string) Both(int n) => (n, n.ToString());

    static (int Low, int High) Limits(int[] all)
    {
        int low = int.MaxValue, high = int.MinValue;
        foreach (int i in all) { low = Math.Min(low, i); high = Math.Max(high, i); }
        return (low, high);
    }

    static int Parse(string s) => int.TryParse(s, out int n) ? n : -1;

    static bool IsNumber(string s) => double.TryParse(s, NumberStyles.Any, CultureInfo.InvariantCulture, out _);

    static string Find(Dictionary<string, int> map, string key)
    {
        if (map.TryGetValue(key, out var found) && found > 1)
            return "found " + found;
        return "no " + found;
    }

    static void Halves(int n, out int half, out int rest) { half = n / 2; rest = n % 2; }

    static int Sum(int n)
    {
        Halves(n, out int a, out int b);
        int total = a * 10 + b;
        while (total > 5 && int.TryParse((total - 6).ToString(), out int next)) total = next;
        return total;
    }

    static void Unnamed()
    {
        var one = new { Name = "x", Size = 3 };
        Console.WriteLine(one.Name + one.Size + one);
        foreach (var g in new[] { 1, 2, 3, 4, 5 }.Select(i => new { Value = i, Odd = i % 2 == 1 }).Where(x => x.Odd))
            Console.WriteLine($"{g.Value} {g.Odd}");
    }

    static void Main()
    {
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        var line = Full(3);
        Console.WriteLine(line.From + " " + line.To + " " + string.Join(",", line.Marks) + " " + line.Named["a"] + " " + line.Named["b"]);
        Console.WriteLine(Show(new Point { X = 1, Y = 2 }) + Choose(true) + Choose(false) + Separate());
        Console.WriteLine(string.Join(";", Lists(4).Select(l => string.Join(",", l))));
        Console.WriteLine(Map()["two"] + string.Join("", Words()) + Count());
        Console.WriteLine(Area(new Size { W = 3, H = 4 }) + Double(new Size { W = 1, H = 2 }).Area);
        var f = new Fixed { A = 1, B = 2 };
        Console.WriteLine(f + " " + (f with { B = 9 }));
        var p = new Person("Ann", 30) { Town = "Lyon" };
        var q = p with { Age = 31, Town = "Nice" };
        Console.WriteLine(p + " " + q + " " + (q with { }) + (p == q));
        var pair = new Pair(1, 2);
        Console.WriteLine(pair with { A = 5 });
        Console.WriteLine(Text(5, 1.5, "abc", null, null) + Text(1, 2, null, 7, new DateTime(2020, 1, 2)) + Fixed3(1.0 / 3));
        var (number, text) = Both(12);
        var limits = Limits(new[] { 4, 1, 9 });
        Console.WriteLine($"{number}{text}{limits.Low}{limits.High}{limits}");
        Console.WriteLine(Parse("42") + Parse("x") + " " + IsNumber("1.5") + Find(Map(), "two") + Find(Map(), "one") + Sum(29));
        Unnamed();
        Console.Write(Built("name", 27));
        var s = new Student("Bob", 20, "Physics");
        Person same = s with { Age = 21 };
        Console.WriteLine(s + " " + same + (same is Student) + s.Equals(same) + (same == s with { Age = 21 }));
        Shape shape = new Circle(2) { Label = "round" };
        Console.WriteLine(shape + " " + shape.Area() + new Box<int>(5).Map(x => x + 0.5));
        var (a, b) = new Pair(3, 4);
        Console.WriteLine(new Seconds(90) + " " + a + b + new Seconds(5).Equals(new Seconds(5)));
        foreach (var kv in Map().OrderBy(kv => kv.Value).Where(kv => kv.Key.Length > 2)) Console.WriteLine($"{kv.Key}={kv.Value}");
        Console.WriteLine("a-b".Twice().Twice(3) + new[] { 3, 4 }.Total(x => x * 2.5));
    }
}
