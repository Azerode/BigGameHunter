// `await` where a method cannot stop: in `catch`, in `finally` and between values.
using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.CompilerServices;
using System.Threading;
using System.Threading.Tasks;

public class Room : IAsyncDisposable
{
    private readonly string name;
    public Room(string name) { this.name = name; Console.WriteLine("open " + name); }
    public async ValueTask DisposeAsync() { await Task.Yield(); Console.WriteLine("close " + name); }
    public int Size => name.Length;
}

public static class Waits
{
    static async Task<int> Fail(int n)
    {
        await Task.Yield();
        if (n % 3 == 0) throw new InvalidOperationException("three " + n);
        if (n % 5 == 0) throw new ArgumentException("five " + n);
        return n;
    }

    // Several answers, one of them with a condition, and `throw;`.
    static async Task<int> Several(int n)
    {
        try
        {
            return await Fail(n) * 10;
        }
        catch (InvalidOperationException e) when (e.Message.Length < 8)
        {
            await Console.Out.WriteLineAsync("short " + e.Message);
            return -1;
        }
        catch (ArgumentException)
        {
            await Console.Out.WriteLineAsync("argument");
            throw;
        }
        catch (Exception e)
        {
            await Console.Out.WriteLineAsync("other " + e.Message);
        }
        await Task.Yield();
        return -2;
    }

    static async Task Loop(int[] all)
    {
        foreach (var n in all)
        {
            try
            {
                if (n == 4) continue;
                if (n == 8) break;
                Console.WriteLine(await Fail(n));
            }
            catch (Exception e)
            {
                await Task.Yield();
                Console.WriteLine("lost " + e.Message);
            }
            finally
            {
                await Task.Yield();
                Console.WriteLine("end of " + n);
            }
        }
    }

    static async Task<string> Using(string name)
    {
        await using var room = new Room(name);
        await using (new Room("inner"))
        {
            if (room.Size > 4) return "large";
        }
        return "small " + await Fail(1);
    }

    static async IAsyncEnumerable<string> Lines(int count, [EnumeratorCancellation] CancellationToken token = default)
    {
        try
        {
            for (var i = 0; i < count; i++)
            {
                await Task.Delay(1, token);
                if (i == 3) yield break;
                yield return "line " + i;
            }
        }
        finally
        {
            await Task.Yield();
            Console.WriteLine("lines done");
        }
        yield return "last";
    }

    static async IAsyncEnumerable<int> Twice(IAsyncEnumerable<int> source)
    {
        await foreach (var x in source.ConfigureAwait(false))
        {
            yield return x;
            yield return x * 2;
        }
    }

    static async IAsyncEnumerable<int> Numbers()
    {
        await using var room = new Room("numbers");
        yield return 1;
        await Task.Yield();
        yield return 2;
    }

    static async Task<int> Nested(int n)
    {
        try
        {
            try { await Fail(n); }
            catch (InvalidOperationException) { await Fail(5); }
            finally { Console.WriteLine("inner"); }
        }
        catch (ArgumentException e)
        {
            await Task.Yield();
            Console.WriteLine("outer " + e.Message);
            return 1;
        }
        return 0;
    }

    static async Task Main()
    {
        await foreach (int x in new Kept()) Console.WriteLine(x);
        foreach (var n in new[] { 1, 3, 33, 5 })
        {
            try { Console.WriteLine(await Several(n)); }
            catch (ArgumentException e) { Console.WriteLine("caught " + e.Message); }
        }
        await Loop(new[] { 1, 3, 4, 5, 8, 9 });
        Console.WriteLine(await Using("abcdef"));
        Console.WriteLine(await Using("abc"));
        await foreach (var line in Lines(2)) Console.WriteLine(line);
        await foreach (var line in Lines(9)) { Console.WriteLine(line); if (line == "line 1") break; }
        await foreach (var line in Lines(9).WithCancellation(CancellationToken.None)) Console.WriteLine(line);
        await foreach (var x in Twice(Numbers())) Console.WriteLine(x);
        Console.WriteLine(await Nested(1) + await Nested(3) + await Nested(5));
    }
}

class Kept : IAsyncEnumerable<int>
{
    public List<int> all = new List<int> { 1, 2, 3 };

    public async IAsyncEnumerator<int> GetAsyncEnumerator(CancellationToken _)
    {
        foreach (int x in all) yield return x;
    }
}
