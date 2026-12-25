// What newer versions of the language add, once the compiler has rewritten it.
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using System.Threading.Tasks;

record Person(string Name, int Age)
{
    public string Title { get; init; } = "none";
}

readonly struct Money
{
    public readonly decimal Amount;
    public Money(decimal amount) { Amount = amount; }
    public override string ToString() => $"{Amount:0.00} EUR";
}

interface IShape
{
    double Area { get; }
    string Text() => "shape of " + Area;
}

class Square : IShape
{
    private readonly double side;
    public Square(double side) => this.side = side;
    public double Area => side * side;
}

static class Modern
{
    static IEnumerable<int> Even(int limit)
    {
        for (int i = 0; i < limit; i += 2) yield return i;
        yield return -1;
    }

    static async Task<int> Slow(int n)
    {
        await Task.Delay(1);
        int total = 0;
        for (int i = 0; i < n; i++)
        {
            await Task.Yield();
            total += i;
        }
        return total;
    }

    static Func<int, int> Adder(int n) => x => x + n;

    static string Kind(object o) => o switch
    {
        null => "nothing",
        int n when n > 10 => "large " + n,
        int n => "number " + n,
        string { Length: > 3 } s => "long text " + s,
        string s => "text " + s,
        Person(var name, _) => "person " + name,
        _ => o.GetType().Name,
    };

    static string Month(string name)
    {
        switch (name)
        {
            case "january": return "1";
            case "february": return "2";
            case "march": return "3";
            case "april": return "4";
            case "may": return "5";
            case "june": return "6";
            case "july": return "7";
            default: return "?";
        }
    }

    static (int Low, int High) Bounds(IEnumerable<int> all)
    {
        int low = int.MaxValue, high = int.MinValue;
        foreach (int n in all) (low, high) = (Math.Min(low, n), Math.Max(high, n));
        return (low, high);
    }

    static int Local(int n)
    {
        int Double(int x) => x * 2 + n;
        return Double(n) + Double(1);
    }

    static string Write()
    {
        using (var w = new StringWriter())
        {
            w.Write("a");
            w.Write(1);
            return w.ToString();
        }
    }

    static int Count(ReadOnlySpan<char> text)
    {
        int n = 0;
        foreach (char c in text) if (char.IsDigit(c)) n++;
        return n;
    }

    static void Main()
    {
        Console.WriteLine(string.Join(" ", Even(7)));
        Console.WriteLine(Slow(5).Result);
        Console.WriteLine(Adder(3)(4));
        var p = new Person("Ann", 30) { Title = "Dr" };
        var q = p with { Age = 31 };
        Console.WriteLine(p + " " + q + " " + (p == q) + " " + (p == new Person("Ann", 30) { Title = "Dr" }));
        foreach (object o in new object[] { null, 5, 50, "abcd", "ab", p, 1.5 }) Console.WriteLine(Kind(o));
        Console.WriteLine(Month("march") + Month("july") + Month("x"));
        var (low, high) = Bounds(new[] { 4, 8, -2 });
        Console.WriteLine($"{low} to {high}, {new Money(12.5m)}");
        Console.WriteLine(Local(5) + Write());
        Console.WriteLine(Count("a1b22") + Count("12345".AsSpan(1, 2)));
        IShape s = new Square(3);
        Console.WriteLine(s.Text());
        var words = new List<string> { "pear", "fig", "apple" };
        Console.WriteLine(string.Join(",", words.Where(w => w.Length > 3).OrderBy(w => w).Select(w => w.ToUpper())));
        int[] numbers = { 1, 2, 3, 4, 5 };
        Console.WriteLine(numbers[^1] + " " + string.Join(",", numbers[1..3]));
        string none = null;
        Console.WriteLine(none?.Length ?? -1);
        none ??= "some";
        Console.WriteLine(none);
        var text = new StringBuilder().Append("x").Append(5).AppendLine("!").ToString();
        Console.Write(text);
        var anonymous = new { A = 1, B = "two" };
        Console.WriteLine(anonymous + anonymous.B);
        var counts = new Dictionary<string, int> { ["a"] = 1, ["b"] = 2 };
        foreach (var (key, value) in counts) Console.WriteLine(key + value);
    }
}
