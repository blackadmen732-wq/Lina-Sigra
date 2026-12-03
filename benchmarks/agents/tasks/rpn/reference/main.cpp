#include <cstdint>
#include <iostream>
#include <optional>
#include <sstream>
#include <string>
#include <vector>

static bool is_number(const std::string& tok) {
    size_t start = (!tok.empty() && tok[0] == '-') ? 1 : 0;
    if (tok.size() == start) return false;
    for (size_t i = start; i < tok.size(); i++)
        if (tok[i] < '0' || tok[i] > '9') return false;
    return true;
}

static std::optional<int64_t> evaluate(const std::string& line) {
    std::vector<int64_t> stack;
    std::istringstream in(line);
    std::string tok;
    while (in >> tok) {
        if (is_number(tok)) {
            stack.push_back(std::stoll(tok));
        } else if (tok == "+" || tok == "-" || tok == "*" || tok == "/") {
            if (stack.size() < 2) return std::nullopt;
            int64_t b = stack.back(); stack.pop_back();
            int64_t a = stack.back(); stack.pop_back();
            if (tok == "+") stack.push_back(a + b);
            else if (tok == "-") stack.push_back(a - b);
            else if (tok == "*") stack.push_back(a * b);
            else {
                if (b == 0) return std::nullopt;
                stack.push_back(a / b);
            }
        } else {
            return std::nullopt;
        }
    }
    if (stack.size() != 1) return std::nullopt;
    return stack[0];
}

int main() {
    std::string line;
    while (std::getline(std::cin, line)) {
        auto r = evaluate(line);
        if (r) std::cout << *r << "\n";
        else std::cout << "error\n";
    }
}
