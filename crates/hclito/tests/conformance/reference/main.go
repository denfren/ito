package main

import (
	"bufio"
	"encoding/json"
	"fmt"
	"os"
	"sort"

	"github.com/hashicorp/hcl/v2"
	"github.com/hashicorp/hcl/v2/hclsyntax"
)

type input struct {
	ID  string `json:"id"`
	Src string `json:"src"`
}

func verdict(id, src string) (v string) {
	defer func() {
		if r := recover(); r != nil {
			v = "reject"
			fmt.Fprintf(os.Stderr, "panic on %s: %v\n", id, r)
		}
	}()
	_, diags := hclsyntax.ParseConfig([]byte(src), id, hcl.InitialPos)
	if diags.HasErrors() {
		return "reject"
	}
	return "accept"
}

func main() {
	in := bufio.NewReaderSize(os.Stdin, 1<<20)
	dec := json.NewDecoder(in)
	var lines []string
	for dec.More() {
		var c input
		if err := dec.Decode(&c); err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(1)
		}
		lines = append(lines, c.ID+" "+verdict(c.ID, c.Src))
	}
	sort.Strings(lines)
	w := bufio.NewWriter(os.Stdout)
	defer w.Flush()
	for _, l := range lines {
		fmt.Fprintln(w, l)
	}
}
