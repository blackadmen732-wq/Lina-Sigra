#include <iostream>
#include <string>

int main() {
    std::string best, word;
    while (std::cin >> word)
        if (word.size() > best.size()) best = word;
    std::cout << best << "\n";
}
