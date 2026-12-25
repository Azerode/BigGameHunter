// Statements that the compiler replaces by others.
using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Text;
using System.Threading;

class Door : IDisposable
{
    private readonly string name;

    public Door(string name) { this.name = name; Console.WriteLine("open " + name); }

    public void Dispose() { Console.WriteLine("close " + name); }
}

struct Key : IDisposable
{
    public int Number;

    public void Dispose() { Console.WriteLine("key " + Number); }
}

class Range : IEnumerable<int>
{
    private readonly int count;

    public Range(int count) { this.count = count; }

    IEnumerator<int> IEnumerable<int>.GetEnumerator() { return new List<int>(new[] { count, count + 1 }).GetEnumerator(); }

    // `foreach` takes this one.
    public Steps GetEnumerator() { return new Steps(count); }

    IEnumerator IEnumerable.GetEnumerator() { return GetEnumerator2(); }

    private IEnumerator GetEnumerator2() { return new[] { "a" }.GetEnumerator(); }

    public struct Steps
    {
        private int now, last;

        public Steps(int last) { now = -1; this.last = last; }

        public int Current { get { return now; } }

        public bool MoveNext() { return ++now < last; }
    }
}

static class Program
{
    static readonly object gate = new object();
    static int total;

    static int Sum(int[] all, List<int> more, string text)
    {
        int sum = 0;
        foreach (int n in all)
        {
            if (n < 0) continue;
            sum += n;
        }
        foreach (int n in more)
        {
            if (n > 100) break;
            sum += n * 2;
        }
        foreach (char c in text) sum += c - 'a';
        foreach (int[] pair in new[] { new[] { 1, 2 }, new[] { 3, 4 } })
        {
            foreach (int n in pair) sum += n;
        }
        return sum;
    }

    static string Old(ArrayList list, Hashtable table)
    {
        StringBuilder all = new StringBuilder();
        foreach (string s in list) all.Append(s).Append(' ');
        foreach (object o in list) all.Append(o);
        foreach (DictionaryEntry e in table) all.Append(e.Key).Append('=').Append(e.Value);
        return all.ToString();
    }

    static int First(IEnumerable<int> all)
    {
        foreach (int n in all) return n;
        return -1;
    }

    static int Count(IEnumerable<string> all)
    {
        int count = 0;
        foreach (string s in all) count++;
        return count;
    }

    static string Ranges(Range r)
    {
        string text = "";
        foreach (int n in r) text += n;
        foreach (int n in (IEnumerable<int>)r) text += n;
        foreach (object o in (IEnumerable)r) text += o;
        return text;
    }

    static T Largest<T>(params T[] all) where T : IComparable<T>
    {
        T best = all[0];
        foreach (T t in all) if (t.CompareTo(best) > 0) best = t;
        return best;
    }

    static List<Func<int>> Captured(int[] all)
    {
        List<Func<int>> result = new List<Func<int>>();
        foreach (int n in all) result.Add(() => n * 10);
        return result;
    }

    static string Read(string text)
    {
        using (StringReader r = new StringReader(text))
        {
            string line;
            int lines = 0;
            while ((line = r.ReadLine()) != null)
            {
                if (line.Length == 0) return "empty line after " + lines;
                lines++;
            }
            return lines + " lines";
        }
    }

    static void Doors()
    {
        using (new Door("one"))
        {
            Console.WriteLine("inside");
        }
        using (Door a = new Door("a"), b = new Door("b"))
        {
            Console.WriteLine(a != b);
        }
        using (Key k = new Key { Number = 7 })
        {
            Console.WriteLine(k.Number);
        }
    }

    static int Locked(int n)
    {
        lock (gate)
        {
            total += n;
            if (total > 5) return total;
        }
        lock (typeof(Program))
        {
            total++;
        }
        return -total;
    }

    static void Main()
    {
        Console.WriteLine(Sum(new[] { 1, -5, 2 }, new List<int> { 3, 4, 500, 6 }, "abc"));
        Console.WriteLine(Old(new ArrayList { "x", "y" }, new Hashtable { { "k", 5 } }));
        Console.WriteLine(First(new[] { 9, 8 }) + " " + First(new int[0]));
        Console.WriteLine(Count(new[] { "p", "q" }));
        Console.WriteLine(Ranges(new Range(3)));
        Console.WriteLine(Largest(3, 9, 4) + Largest("b", "c", "a"));
        foreach (Func<int> f in Captured(new[] { 1, 2, 3 })) Console.WriteLine(f());
        Console.WriteLine(Read("a\nb") + ", " + Read("a\n\nb"));
        Doors();
        Console.WriteLine(Locked(3) + " " + Locked(4) + " " + Monitor.IsEntered(gate));
    }
}
