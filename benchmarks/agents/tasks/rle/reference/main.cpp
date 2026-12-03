#include <iostream>
#include <string>

int main() {
    std::string line;
    while (std::getline(std::cin, line)) {
        std::string out;
        size_t i = 0;
        while (i < line.size()) {
            size_t j = i;
            while (j < line.size() && line[j] == line[i]) j++;
            out += line[i];
            out += std::to_string(j - i);
            i = j;
        }
        std::cout << out << "\n";
    }
}
