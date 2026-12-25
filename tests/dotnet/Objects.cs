// Classes, interfaces, generic types, properties, events and delegates.
using System;
using System.Collections;
using System.Collections.Generic;

namespace Zoo.Animals
{
    public interface INamed
    {
        string Name { get; }
        void Rename(string name);
    }

    public abstract class Animal : INamed, IComparable<Animal>
    {
        private static int count;
        protected readonly int id = 7;
        private string name = "nobody";

        protected Animal(string name)
        {
            this.name = name;
            count++;
        }

        public static int Count { get { return count; } }
        public string Name { get { return name; } protected set { name = value; } }
        public int Legs { get; protected set; } = 4;
        public abstract string Sound();
        public virtual string Describe() => Name + " says " + Sound() + " on " + Legs + " legs " + id;
        void INamed.Rename(string name) { Name = "renamed " + name; }
        public int CompareTo(Animal other) => string.CompareOrdinal(name, other.name);
    }

    public class Dog : Animal
    {
        public Dog() : this("Rex") { }
        public Dog(string name) : base(name.ToUpper()) { }
        public override string Sound() { return "woof"; }
        public class Tail { public bool Wags = true; }
        public Tail MyTail = new Tail();
    }

    public sealed class Bird : Animal
    {
        public Bird(string name) : base(name) { Legs = 2; }
        public override string Sound() => "tweet";
        public override string Describe() => base.Describe() + ", and flies";
    }
}

namespace Zoo
{
    using Animals;

    public delegate int Combine(int a, int b);

    public class Cage<T> : IEnumerable<T> where T : Animal
    {
        private T[] content = new T[2];
        private int count;
        public event EventHandler<string> Added;
        public event Action Emptied { add { log += "+"; } remove { log += "-"; } }
        public string log = "";

        public T this[int index] { get { return content[index]; } set { content[index] = value; } }
        public T this[string name]
        {
            get
            {
                for (int i = 0; i < count; i++)
                    if (content[i].Name == name) return content[i];
                return null;
            }
        }

        public void Add(T one)
        {
            if (count == content.Length) Array.Resize(ref content, count * 2);
            content[count++] = one;
            if (Added != null) Added(this, one.Name);
        }

        public U Find<U>() where U : class, INamed
        {
            for (int i = 0; i < count; i++)
            {
                U u = content[i] as U;
                if (u != null) return u;
            }
            return default(U);
        }

        public IEnumerator<T> GetEnumerator() { return new Walker(this); }
        IEnumerator IEnumerable.GetEnumerator() { return GetEnumerator(); }

        private class Walker : IEnumerator<T>
        {
            private readonly Cage<T> cage;
            private int at = -1;
            public Walker(Cage<T> cage) { this.cage = cage; }
            public T Current { get { return cage.content[at]; } }
            object IEnumerator.Current { get { return Current; } }
            public bool MoveNext() { return ++at < cage.count; }
            public void Reset() { at = -1; }
            public void Dispose() { cage.log += "done"; }
        }
    }

    public static class Tools
    {
        public static string Twice(this string text) { return text + text; }
        public static T Largest<T>(IEnumerable<T> all) where T : IComparable<T>
        {
            T best = default(T);
            bool any = false;
            foreach (T t in all)
            {
                if (!any || t.CompareTo(best) > 0) best = t;
                any = true;
            }
            return best;
        }
        public static int Optional(int a, int b = 5, string c = "x") { return a + b + c.Length; }
    }

    class Program
    {
        static int Plus(int a, int b) { return a + b; }
        private int factor = 3;
        int Times(int a, int b) { return a * b * factor; }

        static void OnAdded(object sender, string name) { Console.WriteLine("added " + name); }

        static void Main(string[] args)
        {
            var cage = new Cage<Animal>();
            cage.Added += OnAdded;
            cage.Add(new Dog());
            cage.Add(new Bird("Tweety"));
            cage.Added -= OnAdded;
            cage.Add(new Dog("Fido"));
            cage.Emptied += null;
            foreach (Animal a in cage) Console.WriteLine(a.Describe());
            INamed named = cage[0];
            named.Rename("Max");
            Console.WriteLine(cage[0].Name + " " + (cage["Tweety"] != null) + " " + (cage["?"] == null));
            Console.WriteLine(cage.Find<Bird>().Name + " " + Animal.Count + cage.log);
            Console.WriteLine(Tools.Largest(new[] { 3, 9, 4 }) + Tools.Largest(new List<string> { "b", "c", "a" }));
            Console.WriteLine("ab".Twice() + Tools.Optional(1) + Tools.Optional(1, 2, "abc"));
            Combine f = Plus;
            f += new Program().Times;
            Console.WriteLine(f(3, 4) + " " + f.GetInvocationList().Length);
            var lookup = new Dictionary<string, List<int>>();
            lookup["a"] = new List<int> { 1, 2 };
            lookup["a"].Add(3);
            List<int> found;
            if (lookup.TryGetValue("a", out found)) Console.WriteLine(found.Count);
            Console.WriteLine(new Dog.Tail().Wags + " " + new Dog().MyTail.Wags);
        }
    }
}
