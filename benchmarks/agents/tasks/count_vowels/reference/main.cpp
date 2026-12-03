#include <iostream>
#include <string>

int main() {
    const std::string vowels = "aeiouAEIOU";
    std::string line;
    while (std::getline(std::cin, line)) {
        int count = 0;
        for (char c : line)
            if (vowels.find(c) != std::string::npos) count++;
        std::cout << count << "\n";
    }
}
