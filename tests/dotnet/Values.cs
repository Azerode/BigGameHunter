// Numbers, characters, texts, enumerations, structures and arrays.
using System;
using System.Collections.Generic;
using System.Globalization;
using System.Text;

enum Color { Red, Green = 5, Blue }

[Flags]
enum Rights : byte { None = 0, Read = 1, Write = 2, Run = 4, All = 7 }

struct Point
{
    public int X, Y;
    public static readonly Point Origin = new Point(0, 0);

    public Point(int x, int y)
    {
        X = x;
        Y = y;
    }

    public int Length2 => X * X + Y * Y;

    public static Point operator +(Point a, Point b) => new Point(a.X + b.X, a.Y + b.Y);
    public static Point operator -(Point a) => new Point(-a.X, -a.Y);
    public static bool operator ==(Point a, Point b) => a.X == b.X && a.Y == b.Y;
    public static bool operator !=(Point a, Point b) => !(a == b);
    public static implicit operator Point(int n) => new Point(n, n);
    public static explicit operator int(Point p) => p.X;
    public override bool Equals(object o) => o is Point && (Point)o == this;
    public override int GetHashCode() => X * 31 + Y;
    public override string ToString() => "(" + X + ", " + Y + ")";
    public void Move(int by) { X += by; Y -= by; }
}

static class Values
{
    const int Limit = 1000;
    const string Name = "quote \" and \\ and \n and é and \u200b";
    static readonly int[] Table = { 3, 1, 4, 1, 5, 9, 2, 6, 5, 3, 5, 8, 9, 7, 9, 3, 2, 3, 8, 4 };
    static readonly byte[] Bytes = { 1, 2, 3, 250, 251, 252 };
    static readonly double[] Reals = { 0.5, 1.5, -2.25, 1e100 };
    static readonly char[] Letters = { 'a', 'b', '\'', '\\' };
    static readonly Color[] Colors = { Color.Red, Color.Blue, Color.Green };

    static uint Hash(string text)
    {
        uint h = 2166136261;
        foreach (char c in text)
        {
            h ^= c;
            h *= 16777619;
        }
        return h;
    }

    static ulong Mix(ulong x, int by) => (x << by) | (x >> (64 - by));
    static int Unsigned(int a, int b) => (int)((uint)a / (uint)b) + (int)((uint)a >> 28) + (a >> 28);
    static bool Above(int a, uint b) => (uint)a > b;
    static long Widen(int a, uint b) => (long)a + b + (long)(ulong)b;
    static byte Narrow(int n) => (byte)n;
    static sbyte Signed(int n) => (sbyte)(n * 3);
    static short Shorten(long n) => (short)n;
    static double Mean(int a, uint b, long c, float d) => (a + (double)b + c + d) / 4;
    static bool Weird(double a, double b) => !(a < b) || !(a >= b);
    static int Checked(int a, int b) { checked { return a * b + (byte)a; } }

    static char Upper(char c) => c >= 'a' && c <= 'z' ? (char)(c - 'a' + 'A') : c;

    static string Describe(Color c)
    {
        switch (c)
        {
            case Color.Red: return "red";
            case Color.Green: return "green";
            default: return c.ToString() + (int)c;
        }
    }

    static Rights Change(Rights r) => (r & ~Rights.Write) | Rights.Run;

    static void Swap(ref int a, ref int b) { int t = a; a = b; b = t; }
    static bool Divide(int a, int b, out int result)
    {
        if (b == 0) { result = 0; return false; }
        result = a / b;
        return true;
    }

    static int Sum(params int[] all)
    {
        int s = 0;
        foreach (int n in all) s += n;
        return s;
    }

    static int Small()
    {
        byte b = 250;
        b += 10;
        b++;
        short s = -5;
        s *= 3;
        ushort u = 65535;
        u++;
        char c = 'a';
        c++;
        return b + s + u + c;
    }

    static string Grid()
    {
        int[,] g = new int[3, 4];
        for (int i = 0; i < 3; i++)
            for (int j = 0; j < 4; j++)
                g[i, j] = i * j;
        g[1, 2] += 5;
        int[,] fixedGrid = { { 1, 2, 3 }, { 4, 5, 6 } };
        int[][] jagged = new int[3][];
        jagged[1] = new int[] { 1, 0, 2 };
        return g[1, 2] + " " + g.GetLength(1) + " " + fixedGrid[1, 0] + " " + jagged[1].Length + (jagged[0] == null);
    }

    static string Nullable(int? n)
    {
        int? twice = n * 2;
        return (n.HasValue ? n.Value : -1) + " " + (twice ?? -7) + " " + (n == 5) + " " + (n > 3);
    }

    static decimal Price(decimal a) => a * 1.2m + 10m;

    static void Main()
    {
        Console.WriteLine("ABC".IndexOf("b", StringComparison.OrdinalIgnoreCase));
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        Console.OutputEncoding = Encoding.UTF8;
        Console.WriteLine(Hash("hello") + " " + Mix(0x123456789abcdef0, 13));
        Console.WriteLine(Unsigned(-100, 7) + " " + Above(-1, 5) + " " + Widen(-5, 4000000000));
        Console.WriteLine(Narrow(300) + " " + Signed(100) + " " + Shorten(70000) + " " + Mean(-1, 4000000000, 5, 1.5f));
        Console.WriteLine(Weird(1, 2) + " " + Weird(double.NaN, 1));
        Console.WriteLine(Checked(12, 13));
        try { Console.WriteLine(Checked(int.MaxValue, 2)); } catch (OverflowException) { Console.WriteLine("overflow"); }
        Console.WriteLine(new string(new[] { Upper('q'), Upper('Z'), Upper('!') }));
        foreach (Color c in Colors) Console.WriteLine(Describe(c));
        Console.WriteLine(Change(Rights.All) + " " + Change(Rights.Read | Rights.Write) + " " + (Rights)9);
        int a = 3, b = 4;
        Swap(ref a, ref b);
        int d;
        bool ok = Divide(a * 10, b, out d);
        Console.WriteLine(a + " " + b + " " + ok + " " + d + " " + Divide(1, 0, out d) + d);
        Console.WriteLine(Sum() + Sum(1, 2, 3) + Sum(Table));
        Console.WriteLine(Small() + " " + Grid());
        Console.WriteLine(Nullable(5) + " " + Nullable(null));
        Console.WriteLine(Price(10.5m) + " " + Limit + Name);
        Point p = new Point(3, 4) + 5;
        p.Move(2);
        Point q = -p;
        Console.WriteLine(p + " " + q + " " + (p == q) + " " + (p != Point.Origin) + " " + (int)p + " " + p.Length2 + p.Equals(p));
        Console.WriteLine(Bytes[3] + Reals[2] + Letters[2] + " " + Letters[1] + Reals.Length);
        object boxed = 5;
        object letter = 'x';
        Console.WriteLine((int)boxed + 1 + " " + letter + " " + (boxed is int) + (boxed is string) + (letter as string == null));
        Console.WriteLine(double.Parse("1.5") + float.MaxValue + (1.0f / 3) + " " + long.MinValue + int.MinValue + ulong.MaxValue);
        int parsed;
        Console.WriteLine(int.TryParse("123", out parsed) ? parsed : -1);
        Console.WriteLine(typeof(int).Name + typeof(List<>).Name + typeof(Dictionary<string, int[]>).Name);
    }
}
