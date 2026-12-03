#include <iostream>
#include <vector>

int main() {
    const int limit = 100000;
    std::vector<bool> sieve(limit + 1, true);
    sieve[0] = sieve[1] = false;
    for (int i = 2; i * i <= limit; i++)
        if (sieve[i])
            for (int j = i * i; j <= limit; j += i) sieve[j] = false;
    int a, b;
    while (std::cin >> a >> b) {
        int count = 0;
        for (int n = a; n <= b; n++) count += sieve[n];
        std::cout << count << "\n";
    }
}
