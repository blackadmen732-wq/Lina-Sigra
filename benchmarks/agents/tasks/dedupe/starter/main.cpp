#include <iostream>
#include <string>

int main() {
    std::string current, line;
    if (!std::getline(std::cin, current)) return 0;
    while (std::getline(std::cin, line)) {
        if (line != current) {
            std::cout << current << "\n";
            current = line;
        }
    }
}
