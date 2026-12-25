// Pointers, native functions, and the rarest parts of the language.
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Threading;

[StructLayout(LayoutKind.Explicit)]
struct Union
{
    [FieldOffset(0)] public uint Whole;
    [FieldOffset(0)] public byte First;
    [FieldOffset(2)] public ushort Second;
}

[StructLayout(LayoutKind.Sequential, Pack = 1)]
struct Header
{
    public byte Kind;
    public int Size;
    public unsafe fixed byte Name[8];
}

static unsafe class Native
{
    [DllImport("libc", EntryPoint = "abs", CallingConvention = CallingConvention.Cdecl)]
    static extern int Absolute(int n);

    [DllImport("libc", CharSet = CharSet.Ansi, SetLastError = true)]
    static extern IntPtr strlen(string text);

    [DllImport("msvcrt", EntryPoint = "abs", CallingConvention = CallingConvention.Cdecl)]
    static extern int AbsoluteOnWindows(int n);

    [DllImport("msvcrt", EntryPoint = "strlen", CharSet = CharSet.Ansi, CallingConvention = CallingConvention.Cdecl)]
    static extern IntPtr LengthOnWindows(string text);

    static int SumAll(int* p, int n)
    {
        int s = 0;
        for (int i = 0; i < n; i++) s += p[i];
        int* end = p + n;
        while (p < end) s += *p++;
        return s + (int)(end - p);
    }

    static uint Checksum(byte[] data)
    {
        uint sum = 0;
        fixed (byte* start = data)
        {
            byte* p = start;
            for (int i = 0; i < data.Length / 4; i++)
            {
                sum += *(uint*)p;
                p += 4;
            }
        }
        return sum;
    }

    static int Letters(string text)
    {
        int n = 0;
        fixed (char* c = text)
        {
            for (char* p = c; *p != 0; p++)
                if (*p >= 'a' && *p <= 'z') n++;
        }
        return n;
    }

    static int Stack()
    {
        int* p = stackalloc int[10];
        for (int i = 0; i < 10; i++) p[i] = i * i;
        return p[3] + p[9];
    }

    static int Fill(Header* h)
    {
        h->Kind = 3;
        h->Size = 0x01020304;
        for (int i = 0; i < 8; i++) h->Name[i] = (byte)('a' + i);
        return h->Name[2] + h->Kind + sizeof(Header);
    }

    static ref int Find(int[] all, int wanted)
    {
        for (int i = 0; i < all.Length; i++)
            if (all[i] == wanted) return ref all[i];
        return ref all[0];
    }

    static void Main()
    {
        int[] a = { 1, 2, 3, 4 };
        fixed (int* p = a) Console.WriteLine(SumAll(p, a.Length));
        Console.WriteLine(Checksum(new byte[] { 1, 0, 0, 0, 2, 0, 0, 1 }));
        Console.WriteLine(Letters("Hello World") + " " + Stack());
        Header h;
        Console.WriteLine(Fill(&h) + " " + h.Size + " " + h.Name[7]);
        Union u = new Union();
        u.Whole = 0x12345678;
        Console.WriteLine(u.First + " " + u.Second);
        bool windows = Environment.OSVersion.Platform == PlatformID.Win32NT;
        int five = windows ? AbsoluteOnWindows(-5) : Absolute(-5);
        IntPtr length = windows ? LengthOnWindows("hello") : strlen("hello");
        Console.WriteLine(five + " " + (int)length);
        Find(a, 3) = 30;
        ref int r = ref Find(a, 4);
        r += 7;
        Console.WriteLine(string.Join(",", a));
        long total = 0;
        object gate = new object();
        lock (gate)
        {
            total += sizeof(long);
        }
        Console.WriteLine(total + " " + sizeof(Union) + (IntPtr.Zero == (IntPtr)0));
        void* nothing = null;
        Console.WriteLine(nothing == null);
        unchecked
        {
            int big = (int)0xdeadbeef;
            Console.WriteLine(big + " " + (uint)big + " " + (ulong)big + " " + (long)(uint)big);
        }
        Interlocked.Increment(ref total);
        Console.WriteLine(total);
    }
}
