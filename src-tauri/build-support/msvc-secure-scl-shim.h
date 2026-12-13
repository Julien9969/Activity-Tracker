// Force-include shim for every C++ translation unit compiled by the
// libduckdb-sys build script (passed via CXXFLAGS "-FI<this file>").
//
// Why this exists:
//   duckdb 1.4.4 vendors fmt 6.1.2, whose <fmt/format.h> contains
//
//       #ifdef _SECURE_SCL
//       template <typename T> using checked_ptr = stdext::checked_array_iterator<T*>;
//
//   The MSVC STL has always defined _SECURE_SCL (yvals.h derives it as 0 or 1
//   from the iterator-debugging level), but VS 18 / MSVC 14.5x removed the
//   deprecated `stdext` namespace, so the above fails with error C2653.
//
//   Including <string> here makes the STL headers initialise first; the
//   #undef then makes fmt 6.1.2 take its portable branch (checked_ptr = T*),
//   which is what later fmt versions do unconditionally. Iterator debugging
//   is off for these compilations, so _SECURE_SCL was 0 anyway: the undef
//   only changes fmt's code path, not any STL behaviour.
//
//   If the toolchain is ever restored to one that still ships `stdext`, or
//   duckdb is upgraded to a fmt without this bug, the shim is inert/harmless.
//
// See DECISIONS.md ("MSVC 14.5x removed stdext") and .cargo/config.toml.
#include <string>
#include <vector>
#include <memory>

#undef _SECURE_SCL