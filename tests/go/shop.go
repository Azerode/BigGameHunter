// Built for each system and processor by tests/go.rs.
package main

import (
	"errors"
	"fmt"
	"os"
	"strings"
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
}
