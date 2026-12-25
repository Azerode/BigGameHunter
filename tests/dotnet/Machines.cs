// Methods that stop and go on later.
using System;
using System.Collections.Generic;
using System.Linq;
using System.Runtime.CompilerServices;
using System.Threading;
using System.Threading.Tasks;

class Resource : IDisposable
{
    public static List<string> Log = new List<string>();
    private readonly string name;

    public Resource(string name) { this.name = name; Log.Add("open " + name); }

    public int Size { get { return name.Length; } }

    public void Dispose() { Log.Add("close " + name); }
}

class Tree<T>
{
    public T Value;
    public Tree<T> Left, Right;

    public IEnumerable<T> All()
    {
        if (Left != null)
        {
            foreach (T v in Left.All()) yield return v;
        }
        yield return Value;
        if (Right != null)
        {
            foreach (T v in Right.All()) yield return v;
        }
    }

    public IEnumerator<U> Each<U>(Func<T, U> f, int limit)
    {
        int count = 0;
        foreach (T v in All())
        {
            if (count++ == limit) yield break;
            yield return f(v);
        }
    }
}

class Store
{
    private int saved = 3;

    public async Task<int> Load(int n)
    {
        await Task.Yield();
        saved += n;
        int more = await Slow(n * 2);
        return saved + more;
    }

    public async Task<int> Slow(int n)
    {
        await Task.Delay(1).ConfigureAwait(false);
        return n + saved;
    }

    public async Task Save(string name, CancellationToken stop)
    {
        using (Resource r = new Resource(name))
        {
            for (int i = 0; i < 3; i++)
            {
                stop.ThrowIfCancellationRequested();
                saved += await Slow(i) * r.Size;
            }
        }
    }
}

static class Program
{
    static IEnumerable<int> Numbers(int from, int to)
    {
        for (int i = from; i <= to; i++)
        {
            yield return i;
        }
    }

    static IEnumerable<int> Endless()
    {
        int a = 0, b = 1;
        while (true)
        {
            yield return a;
            int next = a + b;
            a = b;
            b = next;
        }
    }

    static IEnumerable<string> Files(params string[] names)
    {
        Resource.Log.Add("start");
        using (Resource all = new Resource("all"))
        {
            foreach (string n in names)
            {
                using (Resource r = new Resource(n))
                {
                    if (n == "bad") yield break;
                    yield return n + all.Size;
                    yield return n + r.Size;
                }
            }
        }
        yield return "end";
    }

    static IEnumerable<int> Protected(int n)
    {
        try
        {
            yield return n;
            try
            {
                yield return n * 2;
            }
            finally
            {
                Resource.Log.Add("inner " + n);
            }
            int parsed;
            try
            {
                parsed = int.Parse("x" + n);
            }
            catch (FormatException)
            {
                parsed = -1;
            }
            yield return parsed;
        }
        finally
        {
            Resource.Log.Add("outer " + n);
        }
    }

    static IEnumerable<int> Nothing()
    {
        yield break;
    }

    static IEnumerable<string> Shared(IEnumerable<string> words, int length)
    {
        int seen = 0;
        foreach (string w in words.Where(w => w.Length > length))
        {
            Func<string> label = () => w + ++seen;
            yield return label();
        }
        yield return seen.ToString();
    }

    static async Task<string> Guarded(Func<int, Task<int>> f, int n)
    {
        string result = "";
        for (int i = 0; i < n; i++)
        {
            try
            {
                result += await f(i) + ",";
            }
            catch (InvalidOperationException e)
            {
                result += e.Message;
            }
            finally
            {
                result += ";";
            }
        }
        return result;
    }

    static async Task<int> Sum(params Task<int>[] all)
    {
        int sum = 0;
        foreach (Task<int> t in all)
        {
            sum += await t;
        }
        return sum + (await Task.WhenAll(all)).Length + (sum > 5 ? await all[0] : await all[1]);
    }

    static async Task<T> Same<T>(T value) where T : class
    {
        await Task.Yield();
        return value ?? await Same(value);
    }

    static async void Forget(TaskCompletionSource<int> done)
    {
        await Task.Delay(1);
        done.SetResult(42);
    }

    static async Task Main()
    {
        Console.WriteLine(string.Join(" ", Numbers(3, 7)));
        Console.WriteLine(string.Join(" ", Endless().Skip(5).Take(6)));
        Console.WriteLine(string.Join(" ", Files("one", "three", "bad", "no")));
        Console.WriteLine(string.Join(" ", Files("one", "three").Take(3)));
        Console.WriteLine(string.Join(" ", Protected(4)));
        Console.WriteLine(string.Join(" ", Protected(5).Take(2)) + Nothing().Count());
        Console.WriteLine(string.Join(" ", Shared(new[] { "a", "bcd", "ef" }, 1)));
        Tree<int> t = new Tree<int> { Value = 5, Left = new Tree<int> { Value = 2 }, Right = new Tree<int> { Value = 7 } };
        Console.WriteLine(string.Join(" ", t.All()));
        IEnumerator<string> e = t.Each(n => "<" + n + ">", 2);
        while (e.MoveNext()) Console.Write(e.Current);
        Console.WriteLine();
        Store s = new Store();
        Console.WriteLine(await s.Load(4));
        await s.Save("four", CancellationToken.None);
        Console.WriteLine(await s.Slow(0));
        try
        {
            await s.Save("five", new CancellationToken(true));
        }
        catch (OperationCanceledException)
        {
            Console.WriteLine("stopped");
        }
        Console.WriteLine(await Guarded(async n =>
        {
            await Task.Yield();
            if (n == 1) throw new InvalidOperationException("one");
            return n * 10;
        }, 3));
        Console.WriteLine(await Sum(s.Slow(1), s.Slow(2), Task.FromResult(3)));
        Console.WriteLine(await Same("same"));
        TaskCompletionSource<int> done = new TaskCompletionSource<int>();
        Forget(done);
        Console.WriteLine(await done.Task);
        Console.WriteLine(string.Join("|", Resource.Log));
    }
}
