using System;
using System.Text;

// Code whose jumps are hard to write without `goto`.
class Jumps
{
    static int tries;

    // The compiler looks for these values by halves.
    static string Code(int n)
    {
        switch (n)
        {
            case 3: return "three";
            case 90: return "ninety";
            case 200: return "ok";
            case 301:
            case 302: return "moved";
            case 404: return "missing";
            case 500: return "error";
            case 777: return "lucky";
            case 1200: return "far";
            default: return "?";
        }
    }

    static int Chained(int kind, int value)
    {
        switch (kind)
        {
            case 0:
                value += 1;
                goto case 2;
            case 1:
                if (value > 5) goto default;
                value *= 2;
                break;
            case 2:
                value += 10;
                if (value % 2 == 0) goto case 1;
                Console.WriteLine("odd " + value);
                value -= 3;
                break;
            case 3:
                value -= 1;
                goto case 0;
            default:
                value = -value;
                Console.WriteLine("turned " + value);
                break;
        }
        return value;
    }

    static int Retry(int fails)
    {
        tries = 0;
    again:
        try
        {
            tries++;
            if (tries <= fails) throw new InvalidOperationException("try " + tries);
            return tries * 100;
        }
        catch (InvalidOperationException e)
        {
            Console.WriteLine(e.Message);
            if (tries < 3) goto again;
        }
        return -1;
    }

    // Two ways out of the middle of a loop that is in another one.
    static int Least(int[][] rows, int limit)
    {
        int sum = 0;
        for (int turn = 0; turn < 3; turn++)
        {
            int least = -1;
            if (turn < rows.Length)
            {
                for (int i = 0; i < rows[turn].Length; i++)
                {
                    int value = rows[turn][i];
                    if (value == limit) continue;
                    if (least == -1) least = value;
                    else least = Math.Min(least, value);
                    if (least == 0) break;
                }
            }
            sum = sum * 10 + least;
        }
        return sum;
    }

    // As names in XML: one colon, never first, and a start after it.
    static int Scan(string text, bool one)
    {
        int at = 0;
        int colon = -1;
        while (true)
        {
            if (at < text.Length && char.IsLetter(text[at])) at++;
            else if (at >= text.Length)
            {
                Console.WriteLine("end");
                return -1;
            }
            else Console.WriteLine("bad start " + text[at]);
        rest:
            while (at < text.Length && char.IsLetterOrDigit(text[at])) at++;
            if (at < text.Length && text[at] == ':')
            {
                if (one)
                {
                    if (colon != -1) Console.WriteLine("second colon");
                    colon = at;
                    at++;
                    continue;
                }
                at++;
                goto rest;
            }
            if (at == 0) Console.WriteLine("nothing");
            return colon * 100 + at;
        }
    }

    static bool Parse(string text, out int value)
    {
        value = 0;
        if (text == null) goto wrong;
        text = text.Trim();
        if (text.Length == 0) goto wrong;
        foreach (char c in text)
        {
            if (c < '0' || c > '9') goto wrong;
            value = value * 10 + (c - '0');
            if (value > 10000) goto wrong;
        }
        return true;
    wrong:
        value = -1;
        return false;
    }

    static string Clean(string text)
    {
        var all = new StringBuilder();
        for (int i = 0; i < text.Length; i++)
        {
            char c = text[i];
            switch (c)
            {
                case '\\':
                    if (i + 1 == text.Length) goto default;
                    i++;
                    all.Append('<').Append(text[i]).Append('>');
                    continue;
                case ' ':
                case '\t':
                    if (all.Length == 0) continue;
                    all.Append('_');
                    break;
                case '#':
                    return all + "#";
                default:
                    all.Append(c);
                    break;
            }
            if (all.Length > 12) break;
        }
        return all.ToString();
    }

    static int Main()
    {
        foreach (int n in new[] { -5, 0, 3, 4, 90, 200, 301, 302, 303, 404, 500, 777, 1200, 70000 }) Console.WriteLine(n + " " + Code(n));
        for (int k = -1; k < 5; k++)
            for (int v = 0; v < 8; v += 3) Console.WriteLine(k + " " + v + " " + Chained(k, v));
        for (int f = 0; f < 5; f++) Console.WriteLine(Retry(f));
        var rows = new[] { new[] { 4, 7, 2 }, new[] { 9, 0, 5 }, new int[0] };
        foreach (int limit in new[] { 2, 0, 9 }) Console.WriteLine(Least(rows, limit));
        foreach (string s in new[] { "", "a", "ab:c1", "a:b:c", "1a", "a:", "ab9 c" })
        {
            Console.WriteLine(s + " " + Scan(s, true));
            Console.WriteLine(s + " " + Scan(s, false));
        }
        foreach (string s in new[] { null, "  ", "12", " 9999 ", "99999", "1x" })
        {
            int value;
            Console.WriteLine(Parse(s, out value) + " " + value);
        }
        foreach (string s in new[] { "  a b", "a\\b\\", "ab#c", "a long text with words" }) Console.WriteLine(Clean(s));
        return 0;
    }
}
