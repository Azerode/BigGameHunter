// Built for each system and processor by tests/go.rs.
package main

import (
	"errors"
	"fmt"
	"os"
	"strings"
	"sync"
)

type Item struct {
	Name  string
	Price int
	Tags  []string
}

type Shape interface {
	Area() float64
	Name() string
}

type Square struct{ Side float64 }

func (s Square) Area() float64 { return s.Side * s.Side }
func (s *Square) Name() string { return "square" }

var errEmpty = errors.New("empty list")

//go:noinline
func total(items []Item) (int, error) {
	if len(items) == 0 {
		return 0, errEmpty
	}
	sum := 0
	for _, it := range items {
		sum += it.Price
	}
	return sum, nil
}

//go:noinline
func describe(s Shape) string {
	return s.Name() + ":" + fmt.Sprint(s.Area())
}

//go:noinline
func count(words []string) map[string]int {
	m := make(map[string]int)
	for _, w := range words {
		m[strings.ToLower(w)]++
	}
	return m
}

//go:noinline
func worker(id int, in <-chan int, out chan<- int) {
	defer fmt.Println("worker done", id)
	for v := range in {
		out <- v * v
	}
	close(out)
}

type Till struct {
	lock  sync.Mutex
	sales map[string]int
}

//go:noinline
func (t *Till) sell(name string, price int) int {
	t.lock.Lock()
	defer t.lock.Unlock()
	if price < 0 {
		return -1
	}
	t.sales[name] += price
	return t.sales[name]
}

//go:noinline
func clean(files []*os.File, loud bool) {
	for _, f := range files {
		defer f.Close()
	}
	if loud {
		defer total(nil)
	}
	fmt.Println(len(files))
}

//go:noinline
func size(path string, loud bool) int {
	defer count(nil)
	if loud {
		defer total(nil)
	}
	return len(strings.ToLower(path))
}

func main() {
	items := []Item{{"pen", 3, nil}, {"book", 12, []string{"paper"}}}
	n, err := total(items)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	fmt.Printf("total %d\n", n)
	fmt.Println(describe(&Square{2}), count(os.Args)["go"])
	in, out := make(chan int), make(chan int)
	go worker(1, in, out)
	in <- 7
	fmt.Println(<-out)
	close(in)
	till := &Till{sales: map[string]int{}}
	fmt.Println(till.sell("pen", 3), size("shop.go", len(os.Args) > 1))
	clean([]*os.File{os.Stdin}, len(os.Args) > 1)
}
