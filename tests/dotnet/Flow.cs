// Conditions, loops, jumps and exceptions.
using System;
using System.Collections.Generic;

static class Flow
{
    static int Sign(int n)
    {
        if (n > 0) return 1;
        if (n < 0) return -1;
        return 0;
    }

    static string Grade(int points)
    {
        string result;
        if (points >= 90) result = "A";
        else if (points >= 80) result = "B";
        else if (points >= 70) result = "C";
        else result = "F";
        return result + points;
    }

    static int Collatz(long n)
    {
        int steps = 0;
        while (n != 1)
        {
            n = n % 2 == 0 ? n / 2 : 3 * n + 1;
            steps++;
        }
        return steps;
    }

    static int Digits(int n)
    {
        int count = 0;
        do
        {
            count++;
            n /= 10;
        } while (n != 0);
        return count;
    }

    static List<int> Primes(int limit)
    {
        var found = new List<int>();
        for (int i = 2; i < limit; i++)
        {
            bool prime = true;
            for (int j = 0; j < found.Count; j++)
            {
                if (found[j] * found[j] > i) break;
                if (i % found[j] == 0)
                {
                    prime = false;
                    break;
                }
            }
            if (!prime) continue;
            found.Add(i);
        }
        return found;
    }

    static string Day(int n)
    {
        switch (n)
        {
            case 0: return "Sunday";
            case 1: return "Monday";
            case 2:
            case 3: return "Tuesday or Wednesday";
            case 6:
                n += 10;
                break;
            default:
                n = -n;
                break;
        }
        return n.ToString();
    }

    static int Search(int[][] rows, int wanted)
    {
        for (int i = 0; i < rows.Length; i++)
        {
            for (int j = 0; j < rows[i].Length; j++)
            {
                if (rows[i][j] == wanted) goto found;
            }
        }
        return -1;
    found:
        return wanted * 2;
    }

    static int Skip(int n)
    {
        int sum = 0;
        while (true)
        {
            n--;
            if (n < 0) break;
            if (n % 3 == 0) continue;
            sum += n;
            if (sum > 1000) return sum;
        }
        return sum * 10;
    }

    static string Attempt(int kind)
    {
        string log = "";
        try
        {
            log += "start ";
            if (kind == 1) throw new InvalidOperationException("one");
            if (kind == 2) throw new ArgumentException("two");
            if (kind == 3) return log + "early";
            int zero = kind - 4;
            log += 10 / zero;
        }
        catch (InvalidOperationException e)
        {
            log += e.Message;
        }
        catch (ArgumentException e) when (e.Message.StartsWith("t"))
        {
            log += "filtered " + e.Message;
        }
        catch (DivideByZeroException)
        {
            log += "division";
        }
        finally
        {
            Console.WriteLine("finally " + kind);
        }
        return log;
    }

    static int Nested(int n)
    {
        int total = 0;
        for (int i = 0; i < n; i++)
        {
            try
            {
                try
                {
                    if (i == 2) continue;
                    if (i == 5) break;
                    total += 100 / (i - 1);
                }
                finally
                {
                    total++;
                }
            }
            catch (DivideByZeroException)
            {
                total += 1000;
            }
        }
        return total;
    }

    static bool Between(int n, int low, int high) => n >= low && n <= high || n == 42;

    static bool Odd(int[] a, int i) => !(a != null && i >= 0 && (i < a.Length || a.Length == 0) && a[i] % 2 == 0);

    static int Assignments(int[] a)
    {
        int i = 0;
        a[i++] = i++;
        a[i] = ++i;
        int x, y;
        x = y = a[1] + 5;
        a[2] += x;
        a[x % 3] -= y--;
        a[0] ^= 0x55;
        return x * 100 + y + (i <<= 2);
    }

    static string Read(Queue<string> lines)
    {
        string line;
        string all = "";
        while (lines.Count > 0 && (line = lines.Dequeue()) != null)
        {
            if (line.Length == 0) continue;
            all = all + line + ";";
        }
        return all;
    }

    static string Pick(string a, string b) => a ?? b ?? "none";

    static int Main()
    {
        Console.WriteLine(Sign(5) + Sign(-3) + Sign(0));
        foreach (int p in new[] { 95, 85, 75, 5 }) Console.WriteLine(Grade(p));
        Console.WriteLine(Collatz(27));
        Console.WriteLine(Digits(0) + " " + Digits(12345));
        Console.WriteLine(string.Join(",", Primes(60)));
        for (int i = -1; i < 8; i++) Console.WriteLine(Day(i));
        int[][] rows = { new[] { 1, 2 }, new[] { 3, 4, 5 } };
        Console.WriteLine(Search(rows, 4) + " " + Search(rows, 9));
        Console.WriteLine(Skip(20) + " " + Skip(100));
        for (int i = 0; i < 6; i++) Console.WriteLine(Attempt(i));
        Console.WriteLine(Nested(8));
        Console.WriteLine(Between(5, 1, 10) + " " + Between(50, 1, 10) + " " + Between(42, 1, 10));
        Console.WriteLine(Odd(null, 0) + " " + Odd(new[] { 2, 3 }, 0) + " " + Odd(new[] { 2, 3 }, 1));
        int[] a = { 7, 8, 9 };
        Console.WriteLine(Assignments(a) + " " + string.Join(",", a));
        Console.WriteLine(Read(new Queue<string>(new[] { "a", "", "b", null, "c" })));
        Console.WriteLine(Pick(null, "b") + Pick("a", null) + Pick(null, null));
        return 0;
    }
}
