// Functions with a name inside methods, which older compilers do not have.
using System;
using System.Collections.Generic;
using System.Linq;

class Tree
{
    public int Value;
    public Tree Left, Right;
    private int visits;

    public int Sum(int factor)
    {
        return Walk(this, 0);

        int Walk(Tree t, int depth)
        {
            if (t == null)
            {
                return 0;
            }
            visits++;
            return t.Value * factor + depth + Walk(t.Left, depth + 1) + Walk(t.Right, depth + 1);
        }
    }

    public int Visits => visits;
}

static class Program
{
    static long Factorial(int n)
    {
        if (n < 0) throw new ArgumentException("n");
        return Of(n);

        static long Of(int k) => k < 2 ? 1 : k * Of(k - 1);
    }

    static string Report(IEnumerable<int> values)
    {
        int lines = 0;
        string text = "";
        foreach (int v in values)
        {
            string shown = v.ToString();
            Line(shown);
            void Twice()
            {
                Line(shown + shown);
            }
            if (v > 1) Twice();
        }
        Func<int, bool> even = Even;
        Line(values.Where(even).Count().ToString());
        return text + lines;

        void Line(string s)
        {
            lines++;
            text += s + ";";
        }
        bool Even(int n) => n % 2 == 0;
    }

    static T Largest<T>(T[] items) where T : IComparable<T>
    {
        T best = items[0];
        void Try(T other)
        {
            if (other.CompareTo(best) > 0) best = other;
        }
        foreach (T item in items) Try(item);
        return best;
    }

    static void Swapping(ref int a, ref int b)
    {
        static void Swap(ref int x, ref int y) => (x, y) = (y, x);
        Swap(ref a, ref b);
    }

    static void Main()
    {
        Tree t = new Tree { Value = 5, Left = new Tree { Value = 2 }, Right = new Tree { Value = 7 } };
        Console.WriteLine(t.Sum(10) + " " + t.Visits);
        Console.WriteLine(Factorial(10));
        Console.WriteLine(Report(new[] { 1, 2, 3 }));
        Console.WriteLine(Largest(new[] { "b", "z", "a" }));
        int a = 1, b = 2;
        Swapping(ref a, ref b);
        Console.WriteLine(a + " " + b);
    }
}
