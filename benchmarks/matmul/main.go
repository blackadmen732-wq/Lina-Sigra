package main

import "fmt"

func main() {
	n := 200
	a := [][]float64{}
	b := [][]float64{}
	for i := 0; i < n; i++ {
		ra := []float64{}
		rb := []float64{}
		for j := 0; j < n; j++ {
			ra = append(ra, float64((i*j)%7)/7.0)
			rb = append(rb, float64((i+j)%5)/5.0)
		}
		a = append(a, ra)
		b = append(b, rb)
	}
	total := 0.0
	for i := 0; i < n; i++ {
		for j := 0; j < n; j++ {
			s := 0.0
			for k := 0; k < n; k++ {
				s += a[i][k] * b[k][j]
			}
			total += s
		}
	}
	fmt.Printf("%.6f\n", total)
}
