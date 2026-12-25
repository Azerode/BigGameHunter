// Values whose members are only looked for when the program runs, and members
// that must have a value.
using System;
using System.Collections.Generic;
using System.Diagnostics.CodeAnalysis;
using System.Dynamic;
using System.Threading.Tasks;

class Box
{
    public int Size;
    public string Name { get; set; } = "box";
    public event Action Opened;
    public int this[int i] { get { return Size + i; } set { Size = value - i; } }
    public int Grow(int by) { Size += by; return Size; }
    public T Same<T>(T value) { return value; }
    public void Open() { if (Opened != null) Opened(); }
    public static string Join(string a, string b) { return a + "-" + b; }
    public static string Join(string a, int b) { return a + "+" + b; }
    public void Fill(ref int a, out int b) { b = a; a++; }
}

class Person
{
    public required string Name { get; init; }
    public required int Age;
    public string Town = "?";

    public Person() { }

    [SetsRequiredMembers]
    public Person(string name) { Name = name; Age = 1; }
}

struct Pair
{
    public required int Left { get; set; }
    public int Right;
}

record Animal
{
    public required string Sound { get; init; }
}

class Keeper
{
    dynamic kept = 5;
    public dynamic Last { get; private set; }
    public List<dynamic> All = new List<dynamic>();
    public Dictionary<string, dynamic[]> ByName;

    public dynamic Keep(dynamic value, params dynamic[] more)
    {
        Last = value;
        All.Add(value);
        kept = kept + more.Length;
        return kept;
    }
}

static class Program
{
    static dynamic Members(dynamic box)
    {
        box.Size = 3;
        box.Size += 4;
        box.Size++;
        box.Name = "crate";
        box[2] = 40;
        Console.WriteLine(box.Name + " " + box.Size + " " + box[1]);
        int grown = box.Grow(5);
        box.Grow(1);
        string text = box.Same<string>("same");
        Console.WriteLine(grown + text + box.Name.Length);
        int a = 1, b;
        box.Fill(ref a, out b);
        Console.WriteLine(a + b);
        return box.Size;
    }

    static dynamic Sums(dynamic a, dynamic b)
    {
        Console.WriteLine(a + b);
        Console.WriteLine(a * 2 - b);
        Console.WriteLine(-a);
        Console.WriteLine(~a ^ b);
        Console.WriteLine(a < b);
        if (a > b || a == b) Console.WriteLine("not smaller");
        if (a != null && a < 100) Console.WriteLine("small");
        if (!(a == 3)) Console.WriteLine("not three");
        a += b;
        a <<= 2;
        return a;
    }

    static string Convert(dynamic value)
    {
        int whole = (int)value;
        double wide = value;
        object plain = value;
        long total = 0;
        foreach (var item in (dynamic)new[] { 1, 2, 3 }) total += item;
        return whole + " " + wide + " " + plain + " " + total;
    }

    static void Statics(dynamic part)
    {
        Console.WriteLine(Box.Join("a", part));
        Console.WriteLine(Math.Max(part, 3));
        Func<dynamic, dynamic> twice = x => x + x;
        Console.WriteLine(twice(part));
        dynamic call = (Func<int, int>)(n => n + 1);
        Console.WriteLine(call(4));
        dynamic made = new List<int>(part);
        Console.WriteLine(made.Count);
    }

    static void Events(dynamic box)
    {
        Action open = () => Console.WriteLine("opened");
        box.Opened += open;
        box.Open();
        box.Opened -= open;
        box.Open();
    }

    static void Expando()
    {
        dynamic bag = new ExpandoObject();
        bag.Name = "bag";
        bag.Count = 1;
        bag.Count += 2;
        bag.Say = (Action<string>)(s => Console.WriteLine(s + bag.Name));
        bag.Say("I am ");
        foreach (var pair in (IDictionary<string, object>)bag) if (pair.Key != "Say") Console.WriteLine(pair.Key + "=" + pair.Value);
    }

    static bool More(dynamic a, dynamic b, dynamic box)
    {
        bool both = a > 1 && b > 1 || a == 2;
        while (a > 0) a--;
        box[1] += 2;
        box[(int)a + 1]++;
        Console.WriteLine(Box.Join(b: "x", a: box.Name));
        Console.WriteLine((box as Box) != null ? box.Size.ToString() : "none");
        Console.WriteLine(box is Box);
        Console.WriteLine((b ?? "nothing") + (box?.Name ?? "?"));
        Console.WriteLine($"{b} of {box.Size}");
        try { int big = checked(b + int.MaxValue); Console.WriteLine(big); } catch (OverflowException) { Console.WriteLine("too big"); }
        if (b == null) return false;
        var first = box;
        if (first == null || first.Size == null) return false;
        if (first.Size > 3 && first.Same<int>(b) > 3) { Console.WriteLine("large"); }
        dynamic[] several = { 1, "two", box };
        foreach (dynamic one in several) if (one is string) Console.WriteLine(one.Length);
        several[0] += 5;
        return both ? !(several[0] == 6) : several[0] > 1 && both;
    }

    static IEnumerable<dynamic> Doubles(dynamic a)
    {
        for (int i = 0; i < 3; i++) yield return a * i;
    }

    static async Task<dynamic> Later<T>(T first, dynamic rest)
    {
        dynamic start = first;
        await Task.Yield();
        start += rest;
        int more = await (dynamic)Task.FromResult(4);
        await (dynamic)Task.Delay(1);
        return start + more + await (dynamic)Task.FromResult(rest);
    }

    static void Main()
    {
        Console.WriteLine(More(3, 4, new Box()));
        foreach (dynamic d in Doubles(4)) Console.WriteLine(d + 1);
        Console.WriteLine(Later(1, 2).Result);
        Console.WriteLine(Members(new Box()));
        Console.WriteLine(Sums(3, 4));
        Console.WriteLine(Sums(5, 1));
        Console.WriteLine(Convert(7));
        Statics(5);
        Events(new Box());
        Expando();
        var keeper = new Keeper();
        Console.WriteLine(keeper.Keep("x", 1, 2) + keeper.Last + keeper.All.Count);
        var person = new Person { Name = "Ann", Age = 30 };
        var other = new Person("Bob") { Town = "Here" };
        Console.WriteLine(person.Name + person.Age + other.Name + other.Age + other.Town);
        var pair = new Pair { Left = 1, Right = 2 };
        Console.WriteLine(pair.Left + pair.Right);
        Console.WriteLine(new Animal { Sound = "moo" });
        try { ((dynamic)person).Missing(); } catch (Microsoft.CSharp.RuntimeBinder.RuntimeBinderException) { Console.WriteLine("missing"); }
    }
}
