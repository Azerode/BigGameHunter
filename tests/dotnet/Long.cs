// Short forms of the language that the compiler replaces by long ones.
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Threading.Tasks;

public abstract record Shape;
public record Circle(double Radius) : Shape;
public record Box(double Width, double Height) : Shape;
public class Person { public string Name; public int Age; public Person Boss; }

public static class Longer
{
    public static int Colour(string name)
    {
        switch (name)
        {
            case "red": return 1;
            case "green": return 2;
            case "blue": return 3;
            case "yellow": return 4;
            case "orange": return 5;
            case "violet": return 6;
            case "black": return 7;
            case "white": return 8;
            default: return 0;
        }
    }

    public static string Few(string name)
    {
        switch (name)
        {
            case "a": Console.WriteLine("first"); break;
            case "bb": case "cc": Console.WriteLine("second"); break;
            case null: return "none";
        }
        return name;
    }

    public static string Expression(string s) => s switch
    {
        "one" => "1", "two" => "2", "three" => "3", "four" => "4", "five" => "5", "six" => "6", "seven" => "7", _ => "?",
    };

    public static double Area(Shape s) => s switch
    {
        Circle c => Math.PI * c.Radius * c.Radius,
        Box { Width: 0 } => 0,
        Box(var w, var h) when w == h => w * w,
        Box b => b.Width * b.Height,
        null => throw new ArgumentNullException(nameof(s)),
        _ => -1,
    };

    public static string Kind(object o)
    {
        switch (o)
        {
            case int n when n > 10: return "large " + n;
            case int n: return "int " + n;
            case string { Length: > 3 } t: return "text " + t;
            case string t: return "short " + t;
            case null: return "nothing";
            default: return "other";
        }
    }

    public static bool Pattern(Person p) => p is { Age: >= 18 and < 65, Boss: { Name: "Ann" } };
    public static bool Letter(char c) => c is >= 'a' and <= 'z' or >= 'A' and <= 'Z' or '_';
    public static bool Not(object o) => o is not string;
    public static string Size(int n) => n switch { < 0 => "negative", 0 => "zero", < 10 => "small", < 100 => "medium", _ => "large" };

    public static (int Low, int High) Range(int[] list)
    {
        int low = int.MaxValue, high = int.MinValue;
        foreach (var x in list) { low = Math.Min(low, x); high = Math.Max(high, x); }
        return (low, high);
    }

    public static int Spread(int[] list)
    {
        var (low, high) = Range(list);
        return high - low;
    }

    public static int Width(int[] list)
    {
        var r = Range(list);
        return r.High - r.Low;
    }

    public static void Swap(ref int a, ref int b) => (a, b) = (b, a);

    public static int Pairs(Dictionary<string, int> all)
    {
        int n = 0;
        foreach (var (key, value) in all) n += key.Length * value;
        return n;
    }

    public static async Task<string> Read(string path)
    {
        try { return await File.ReadAllTextAsync(path); }
        catch (FileNotFoundException e)
        {
            await Console.Out.WriteLineAsync(e.GetType().Name);
            return "missing";
        }
        finally { await Task.Delay(1); }
    }

    public static async IAsyncEnumerable<int> Count(int n)
    {
        for (int i = 0; i < n; i++) { await Task.Delay(1); yield return i; }
    }

    public static async Task<int> Sum(int n)
    {
        int sum = 0;
        await foreach (var x in Count(n)) sum += x;
        return sum;
    }

    public static IEnumerable<string> Query(List<Person> people) =>
        from p in people
        where p.Age > 20
        orderby p.Name descending
        select p.Name + p.Age;

    public static IEnumerable<string> Join(List<Person> people, string[] names) =>
        from p in people
        from n in names
        let full = p.Name + n
        where full.Length > 4
        select full;

    public static string Local<T>(T[] items)
    {
        return Show(items[0]) + Show(items.Length);
        static string Show<U>(U x) => "[" + x + "]";
    }

    public static async Task Main()
    {
        foreach (var s in new[] { "red", "white", "one", "seven", "a", "cc", null, "zz" }) Console.WriteLine($"{(s == null ? 0 : Colour(s))} {Few(s)} {Expression(s ?? "")}");
        foreach (var s in new Shape[] { new Circle(1), new Box(0, 2), new Box(2, 2), new Box(2, 3) }) Console.WriteLine(Area(s).ToString("F3", System.Globalization.CultureInfo.InvariantCulture));
        foreach (var o in new object[] { 5, 50, "abc", "abcd", null, 1.5 }) Console.WriteLine(Kind(o) + Not(o));
        Console.WriteLine(Pattern(new Person { Age = 30, Boss = new Person { Name = "Ann" } }));
        foreach (var c in "aZ_1") Console.WriteLine(Letter(c));
        foreach (var n in new[] { -1, 0, 5, 50, 500 }) Console.WriteLine(Size(n));
        int[] list = { 3, 9, 4 };
        Console.WriteLine(Spread(list) + Width(list));
        Swap(ref list[0], ref list[1]);
        Console.WriteLine(list[0]);
        Console.WriteLine(Pairs(new Dictionary<string, int> { ["ab"] = 3, ["c"] = 4 }));
        Console.WriteLine(await Read("/nowhere/none.txt").ContinueWith(t => t.IsFaulted ? "bad" : t.Result));
        Console.WriteLine(await Sum(4));
        var people = new List<Person> { new Person { Name = "Bob", Age = 30 }, new Person { Name = "Zoe", Age = 40 }, new Person { Name = "Kid", Age = 4 } };
        Console.WriteLine(string.Join(",", Query(people)) + string.Join(",", Join(people, new[] { "x", "yy" })));
        Console.WriteLine(Local(new[] { 1.5 }));
    }
}
