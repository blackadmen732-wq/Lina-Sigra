#include <iostream>
#include <string>

int main() {
    std::string line, previous;
    bool first = true;
    while (std::getline(std::cin, line)) {
        if (first || line != previous) std::cout << line << "\n";
        previous = line;
        first = false;
    }
}
