#include <algorithm>
#include <cstdint>
#include <cstdlib>
#include <iostream>
#include <string>
#include <vector>

int main() {
    std::vector<int64_t> values;
    std::string line;
    while (std::getline(std::cin, line)) {
        if (line.find_first_not_of(" \t") == std::string::npos) continue;
        values.push_back(std::stoll(line));
    }
    std::sort(values.begin(), values.end());
    size_t n = values.size();
    if (n == 0) {
        std::cout << "none\n";
    } else if (n % 2 == 1) {
        std::cout << values[n / 2] << "\n";
    } else {
        int64_t total = values[n / 2 - 1] + values[n / 2];
        if (total % 2 == 0) std::cout << total / 2 << "\n";
        else std::cout << (total < 0 ? "-" : "") << std::llabs(total) / 2 << ".5\n";
    }
}
