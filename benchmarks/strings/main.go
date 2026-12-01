package main

import (
	"fmt"
	"strconv"
	"strings"
)

func main() {
	var b strings.Builder
	for i := 0; i < 300000; i++ {
		b.WriteString(strconv.Itoa(i))
		b.WriteByte(',')
	}
	s := b.String()
	parts := strings.Split(s, ",")
	total := int64(0)
	for _, p := range parts {
		if v, err := strconv.ParseInt(p, 10, 64); err == nil {
			total += v
		}
	}
	fmt.Println(len(s), len(parts), total)
}
