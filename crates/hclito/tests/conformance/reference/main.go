package main

import (
	"bufio"
	"encoding/json"
	"fmt"
	"os"
	"sort"

	"github.com/hashicorp/hcl/v2"
	"github.com/hashicorp/hcl/v2/hclsyntax"
	"github.com/zclconf/go-cty/cty"
	ctyjson "github.com/zclconf/go-cty/cty/json"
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

func readInputs() []input {
	in := bufio.NewReaderSize(os.Stdin, 1<<20)
	dec := json.NewDecoder(in)
	var cases []input
	for dec.More() {
		var c input
		if err := dec.Decode(&c); err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(1)
		}
		cases = append(cases, c)
	}
	return cases
}

func verdicts() {
	cases := readInputs()
	lines := make([]string, 0, len(cases))
	for _, c := range cases {
		lines = append(lines, c.ID+" "+verdict(c.ID, c.Src))
	}
	sort.Strings(lines)
	w := bufio.NewWriter(os.Stdout)
	defer w.Flush()
	for _, l := range lines {
		fmt.Fprintln(w, l)
	}
}

func literalValue(id, src string) (cty.Value, error) {
	file, diags := hclsyntax.ParseConfig([]byte(src), id, hcl.InitialPos)
	if diags.HasErrors() {
		return cty.NilVal, fmt.Errorf("%s: %s", id, diags.Error())
	}
	body := file.Body.(*hclsyntax.Body)
	if len(body.Blocks) != 0 {
		return cty.NilVal, fmt.Errorf("%s: document has blocks", id)
	}
	attrs := make(map[string]cty.Value, len(body.Attributes))
	for name, attr := range body.Attributes {
		val, diags := attr.Expr.Value(nil)
		if diags.HasErrors() {
			return cty.NilVal, fmt.Errorf("%s: %s: %s", id, name, diags.Error())
		}
		attrs[name] = val
	}
	return cty.ObjectVal(attrs), nil
}

func values() {
	cases := readInputs()
	lines := make([]string, 0, len(cases))
	for _, c := range cases {
		val, err := literalValue(c.ID, c.Src)
		if err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(1)
		}
		raw, err := ctyjson.Marshal(val, val.Type())
		if err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(1)
		}
		lines = append(lines, c.ID+"\t"+string(raw))
	}
	sort.Strings(lines)
	w := bufio.NewWriter(os.Stdout)
	defer w.Flush()
	for _, l := range lines {
		fmt.Fprintln(w, l)
	}
}

func main() {
	if len(os.Args) > 1 && os.Args[1] == "values" {
		values()
		return
	}
	verdicts()
}
