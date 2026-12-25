// Functions inside methods, and the variables that they share.
using System;
using System.Collections.Generic;
using System.Linq;

delegate bool TryRead(string text, out int value);

class Counter
{
    private int total;
    private readonly string name;
    public event Action<int> Changed;

    public Counter(string name, int start)
    {
        this.name = name;
        total = start;
        Changed += n => total += n;
        Changed += n => Console.WriteLine(this.name + " " + total + " " + start);
    }

    public void Add(int n)
    {
        if (Changed != null) Changed(n);
    }

    public Func<int> Reader()
    {
        return () => total;
    }

    public Func<int, int> Scaled(int factor)
    {
        int calls = 0;
        return n =>
        {
            calls++;
            if (n < 0)
            {
                return -calls;
            }
            return n * factor + total + calls;
        };
    }
}

class Box<T>
{
    public List<T> Items = new List<T>();

    public List<U> Map<U>(Func<T, U> f, T extra)
    {
        List<U> result = new List<U>();
        Items.ForEach(x => result.Add(f(x)));
        Action last = () => result.Add(f(extra));
        last();
        return result;
    }
}

static class Program
{
    static List<Func<int>> Loops(int count)
    {
        List<Func<int>> all = new List<Func<int>>();
        int outside = 100;
        for (int i = 0; i < count; i++)
        {
            int copy = i * i;
            all.Add(() => copy + outside);
            if (i % 2 == 0)
            {
                string text = "even" + i;
                all.Add(() => text.Length + copy);
            }
        }
        outside++;
        return all;
    }

    static int Nested(int a)
    {
        Func<int, Func<int, int>> add = x => y => x + y + a;
        a++;
        Func<int, int> five = add(5);
        return five(1) + add(2)(3);
    }

    static bool ReadInt(string text, out int value)
    {
        TryRead read = delegate(string t, out int v)
        {
            v = 0;
            foreach (char c in t)
            {
                if (c < '0' || c > '9')
                {
                    return false;
                }
                v = v * 10 + (c - '0');
            }
            return t.Length > 0;
        };
        return read(text, out value);
    }

    static string Queries(string[] words, int shortest)
    {
        IEnumerable<string> found = words.Where(w => w.Length >= shortest).OrderBy(w => w.Length).ThenBy(w => w, StringComparer.Ordinal);
        Dictionary<int, List<string>> groups = words.GroupBy(w => w.Length).ToDictionary(g => g.Key, g => g.OrderBy(w => w).ToList());
        int letters = words.Select(w => w.Length).Aggregate(0, (sum, n) => sum + n);
        return string.Join(",", found.ToArray()) + " " + groups.Count + " " + letters;
    }

    static int Guarded(Func<int, int> f, int n)
    {
        int tries = 0;
        Action attempt = () =>
        {
            try
            {
                tries++;
                n = f(n);
            }
            catch (InvalidOperationException e)
            {
                n = e.Message.Length;
            }
        };
        attempt();
        attempt();
        return n * 10 + tries;
    }

    static T Pick<T>(IList<T> items, Predicate<T> wanted, T none) where T : class
    {
        T found = null;
        Action<int> look = i =>
        {
            if (found == null && wanted(items[i]))
            {
                found = items[i];
            }
        };
        for (int i = 0; i < items.Count; i++)
        {
            look(i);
        }
        return found ?? none;
    }

    static int Twice(int n)
    {
        return n * 2;
    }

    static void Main()
    {
        Counter c = new Counter("first", 10);
        c.Add(5);
        c.Add(7);
        Console.WriteLine(c.Reader()());
        Func<int, int> scaled = c.Scaled(3);
        Console.WriteLine(scaled(4) + " " + scaled(-1) + " " + scaled(4));
        foreach (Func<int> f in Loops(4))
        {
            Console.Write(f() + " ");
        }
        Console.WriteLine();
        Console.WriteLine(Nested(1));
        int read;
        Console.WriteLine(ReadInt("1234", out read) + " " + read);
        Console.WriteLine(ReadInt("12x4", out read) + " " + read);
        Console.WriteLine(Queries(new[] { "pear", "fig", "apple", "kiwi", "banana" }, 4));
        Console.WriteLine(Guarded(n => n * n, 3));
        Console.WriteLine(Guarded(n => { throw new InvalidOperationException("four"); }, 3));
        Console.WriteLine(Pick(new[] { "a", "bcd", "ef" }, s => s.Length > 1, "none"));
        Box<int> box = new Box<int>();
        box.Items.AddRange(new[] { 1, 2, 3 });
        Console.WriteLine(string.Join("|", box.Map(x => "n" + x, 9).ToArray()));
        Func<int, int> twice = Twice;
        Func<int, int> both = twice;
        both += n => n + 1;
        Console.WriteLine(twice(21) + " " + both(3));
        Array.ForEach(new[] { 3, 4 }, Console.WriteLine);
    }
}
