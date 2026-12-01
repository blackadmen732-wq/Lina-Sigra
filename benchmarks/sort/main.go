package main

import (
	"fmt"
	"sort"
)

func main() {
	x := int64(42)
	xs := make([]int64, 0, 1000000)
	for i := 0; i < 1000000; i++ {
		x = (x*1103515245 + 12345) % 2147483648
		xs = append(xs, x)
	}
	sort.SliceStable(xs, func(a, b int) bool { return xs[a] < xs[b] })
	fmt.Println(xs[0], xs[500000], xs[999999])
}
