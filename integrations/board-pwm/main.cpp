// SPDX-License-Identifier: GPL-3.0-or-later
#ifndef _WIN64
#error Build the AIMB-788 inspector for 64-bit Windows.
#endif

#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <cstdint>
#include <Susi4.h>
#include "inspect.hpp"
#include <iostream>

int main(int argc, char** argv) {
    return nocue::run(argc, argv, std::cout);
}
