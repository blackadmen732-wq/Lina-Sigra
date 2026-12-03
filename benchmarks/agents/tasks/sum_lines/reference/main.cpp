#include <cstdint>
#include <iostream>
#include <string>

int main() {
    int64_t total = 0;
    std::string line;
    while (std::getline(std::cin, line)) {
        if (line.find_first_not_of(" \t") == std::string::npos) continue;
        total += std::stoll(line);
    }
    std::cout << total << "\n";
}
