#include <iostream>
#include <string>

int main() {
    std::string line;
    std::getline(std::cin, line);
    int shift = ((std::stoi(line) % 26) + 26) % 26;
    while (std::getline(std::cin, line)) {
        for (char& c : line) {
            if (c >= 'a' && c <= 'z') c = (char)((c - 'a' + shift) % 26 + 'a');
            else if (c >= 'A' && c <= 'Z') c = (char)((c - 'A' + shift) % 26 + 'a');
        }
        std::cout << line << "\n";
    }
}
