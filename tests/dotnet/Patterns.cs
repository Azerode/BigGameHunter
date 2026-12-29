// Tests on what a value is, and generic functions inside methods.
using System;
using System.Collections.Generic;
using System.Linq;
using System.Text;
abstract class Shape { public int Id; }
class Circle : Shape { public double R; }
class Rect : Shape { public double W, H; public Point At; }
struct Point { public int X; public int Y; }
class Box<T> {
    public T Value;
    public string Show<U>(U other) {
        return Pair<int>(3) + Pair<string>("z") + One(4.5);
        string Pair<V>(V v) => typeof(V).Name + v + other + Value;
        static string One<W>(W w) where W : struct { return "one" + w + typeof(U).Name; }
    }
}
class P {
    static T Pick<T>(T a, T b, bool first) { return Choose(a, b); T Choose<K>(K x, K y) where K : T => first ? x : y; }
    static void Plain() {
        int count = 0;
        Say("a"); Say(5); Say(new List<int> { 1 }); Console.WriteLine(Largest(3, 9) + Largest("a", "b"));
        Console.WriteLine(count);
        void Say<T>(T what) { count++; Console.WriteLine(typeof(T).Name + what); }
        static T Largest<T>(T a, T b) where T : IComparable<T> { return a.CompareTo(b) > 0 ? a : b; }
    }
    static string Kind(object o) {
        switch (o) {
            case null: return "null";
            case int n when n > 10: return "big " + n;
            case int n: return "int " + n;
            case string s: return "text " + s.Length;
            case Circle c when c.R > 2: return "wide circle";
            case Circle c: return "circle " + c.R;
            case Rect { W: 1.0, H: 1.0 }: return "unit";
            case Rect r: return "rect " + r.W * r.H;
            default: return "other";
        }
    }
    static double Area(Shape s) => s switch { Circle c => Math.PI * c.R * c.R, Rect { W: var w, H: var h } => w * h, _ => 0 };
    static bool Test(object o) { if (o is Circle c && c.R > 1) { Console.WriteLine(c.R); return true; } return o is Rect; }
    static bool Not(object o) { if (!(o is string s)) return false; Console.WriteLine(s); return s.Length > 1; }
    static bool Letter(char c) => c is >= 'a' and <= 'z' or >= 'A' and <= 'Z' or '_';
    static string Size(int n) => n switch { < 0 => "negative", 0 => "zero", < 10 => "small", >= 10 and < 100 => "medium", _ => "large" };
    static bool Prop(Rect r) => r is { At: { X: 1, Y: > 2 }, W: > 0 };
    static string Two(int a, bool b) => (a, b) switch { (1, true) => "one", (1, false) => "not one", (_, true) => "yes", _ => "no" };
    static int List(int[] a) => a switch { [] => 0, [var x] => x, [1, ..] => 1, [.., 9] => 9, _ => -1 };
    static string Day(DayOfWeek d) => d switch { DayOfWeek.Monday => "m", DayOfWeek.Friday => "f", _ => throw new ArgumentException("d") };
    static void Main() {
        Console.WriteLine(new Box<int> { Value = 7 }.Show("o")); Console.WriteLine(Pick("a", "b", false)); Plain();
        foreach (var o in new object[] { null, 50, 5, "abc", new Circle { R = 3 }, new Circle { R = 1 }, new Rect { W = 1, H = 1 }, new Rect { W = 2, H = 5 }, 1.5 }) { Console.WriteLine(Kind(o)); Console.WriteLine(Test(o)); Console.WriteLine(Not(o)); if (o is Shape s) Console.WriteLine(Area(s)); }
        foreach (char c in "aZ_1{[@") Console.WriteLine(Letter(c)); foreach (int i in new[] { -4, 0, 5, 50, 500 }) Console.WriteLine(Size(i));
        Console.WriteLine(Prop(new Rect { W = 1, At = new Point { X = 1, Y = 3 } })); Console.WriteLine(Prop(null));
        Console.WriteLine(Two(1, true) + Two(1, false) + Two(2, true) + Two(2, false)); Console.WriteLine(List(new int[0]) + List(new[] { 5 }) + List(new[] { 1, 2 }) + List(new[] { 3, 9 }) + List(new[] { 3, 4 })); Console.WriteLine(Day(DayOfWeek.Friday));
    }
}
