package main

import "fmt"

type Tree struct {
	l, r *Tree // both nil for a leaf
}

func make_(depth int) *Tree {
	if depth == 0 {
		return &Tree{&Tree{}, &Tree{}}
	}
	return &Tree{make_(depth - 1), make_(depth - 1)}
}

func check(t *Tree) int {
	if t.l == nil {
		return 0
	}
	return 1 + check(t.l) + check(t.r)
}

func main() {
	maxDepth, minDepth := 16, 4
	stretch := maxDepth + 1
	fmt.Printf("stretch tree of depth %d\t check: %d\n", stretch, check(make_(stretch)))
	longLived := make_(maxDepth)
	for d := minDepth; d <= maxDepth; d += 2 {
		iterations := 1 << (maxDepth - d + minDepth)
		sum := 0
		for i := 0; i < iterations; i++ {
			sum += check(make_(d))
		}
		fmt.Printf("%d\t trees of depth %d\t check: %d\n", iterations, d, sum)
	}
	fmt.Printf("long lived tree of depth %d\t check: %d\n", maxDepth, check(longLived))
}
