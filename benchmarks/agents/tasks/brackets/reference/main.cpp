#include <iostream>
#include <string>
#include <vector>

static bool balanced(const std::string& line) {
    std::vector<char> stack;
    for (char c : line) {
        if (c == '(' || c == '[' || c == '{') {
            stack.push_back(c);
        } else if (c == ')' || c == ']' || c == '}') {
            char open = c == ')' ? '(' : c == ']' ? '[' : '{';
            if (stack.empty() || stack.back() != open) return false;
            stack.pop_back();
        }
    }
    return stack.empty();
}

int main() {
    std::string line;
    while (std::getline(std::cin, line)) std::cout << (balanced(line) ? "yes" : "no") << "\n";
}
