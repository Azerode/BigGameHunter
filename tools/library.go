// Writes src/packs/go/library.txt: what the functions of the standard library of
// Go receive and return, without the generic ones. The sources of Go come with it.
//
//	GO111MODULE=off CGO_ENABLED=0 go run tools/library.go > src/packs/go/library.txt
//
// Each part has a letter: `s` a text, `l` a slice, `e` an interface, `p` an
// address, `i` an integer of the size of an address, `1` to `8` an integer of
// this size, `f` and `d` floating point numbers, `*` an array of several values.
package main

import (
	"fmt"
	"go/ast"
	"go/build"
	"go/importer"
	"go/parser"
	"go/token"
	"go/types"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strings"
)

func kind(t types.Type) string {
	switch u := t.Underlying().(type) {
	case *types.Basic:
		switch u.Kind() {
		case types.String:
			return "s"
		case types.Bool, types.Int8, types.Uint8:
			return "1"
		case types.Int16, types.Uint16:
			return "2"
		case types.Int32, types.Uint32:
			return "4"
		case types.Int64, types.Uint64:
			return "8"
		case types.Float32:
			return "f"
		case types.Float64:
			return "d"
		case types.Complex64:
			return "ff"
		case types.Complex128:
			return "dd"
		case types.UnsafePointer:
			return "p"
		}
		return "i"
	case *types.Slice:
		return "l"
	case *types.Interface:
		return "e"
	case *types.Struct:
		all := ""
		for i := 0; i < u.NumFields(); i++ {
			all += kind(u.Field(i).Type())
		}
		return all
	case *types.Array:
		if u.Len() == 0 {
			return ""
		}
		if u.Len() == 1 {
			return kind(u.Elem())
		}
		return "*"
	}
	return "p"
}

func tuple(t *types.Tuple) string {
	all := ""
	for i := 0; i < t.Len(); i++ {
		all += kind(t.At(i).Type())
	}
	if all == "" {
		return "-"
	}
	return all
}

// Packages that ordinary programs do not have.
func left(path string) bool {
	for _, p := range []string{"vendor/", "crypto/internal/cryptotest", "testing", "internal/trace", "internal/test", "internal/fuzz"} {
		if strings.HasPrefix(path, p) {
			return true
		}
	}
	return false
}

func main() {
	list, err := exec.Command("go", "list", "std").Output()
	if err != nil {
		panic(err)
	}
	set := token.NewFileSet()
	from := importer.ForCompiler(set, "source", nil)
	for _, path := range strings.Fields(string(list)) {
		if path == "unsafe" || left(path) {
			continue
		}
		var out []string
		p, err := build.Import(path, "", 0)
		if err != nil {
			fmt.Fprintln(os.Stderr, path, err)
			continue
		}
		var files []*ast.File
		for _, name := range p.GoFiles {
			f, err := parser.ParseFile(set, filepath.Join(p.Dir, name), nil, parser.SkipObjectResolution)
			if err != nil {
				panic(err)
			}
			files = append(files, f)
		}
		config := types.Config{Importer: from, FakeImportC: true, IgnoreFuncBodies: true, Error: func(error) {}}
		info := &types.Info{Defs: map[*ast.Ident]types.Object{}}
		config.Check(path, set, files, info)
		for _, f := range files {
			for _, d := range f.Decls {
				d, ok := d.(*ast.FuncDecl)
				if !ok {
					continue
				}
				o, ok := info.Defs[d.Name].(*types.Func)
				if !ok {
					continue
				}
				s := o.Type().(*types.Signature)
				if s.TypeParams() != nil || s.RecvTypeParams() != nil {
					continue
				}
				name, first := o.Name(), ""
				if r := s.Recv(); r != nil {
					t, star := r.Type(), false
					if p, ok := t.(*types.Pointer); ok {
						t, star = p.Elem(), true
					}
					n, ok := t.(*types.Named)
					if !ok {
						continue
					}
					first = kind(r.Type())
					if star {
						name = "(*" + n.Obj().Name() + ")." + o.Name()
					} else {
						name = n.Obj().Name() + "." + o.Name()
					}
				}
				in := tuple(s.Params())
				if first != "" {
					in = first + strings.TrimSuffix(in, "-")
				}
				out = append(out, name+" "+in+" "+tuple(s.Results()))
			}
		}
		if len(out) > 0 {
			sort.Strings(out)
			fmt.Println("=" + path)
			fmt.Println(strings.Join(out, "\n"))
		}
	}
}
