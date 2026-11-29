# Origin of `tests/gnu_make_testsuite`

The files in `tests/gnu_make_testsuite/` are the official GNU make 4.4.1 Perl suite (tests/run_make_tests.pl and tests/scripts/)
from GNU make 4.4.1, copied from the official tarball and not
modified.

- Upstream package: GNU make
- Version: 4.4.1
- Released: 26 February 2023
- Official download directory: <https://ftp.gnu.org/gnu/make/>
- Tarball: <https://ftp.gnu.org/gnu/make/make-4.4.1.tar.gz>
- SHA-256: `dd16fb1d67bfab79a72f5e8390735c49e3e8e70b4945a15ab1f81ddb78658fb3`
- License of the imported tests: GNU GPL version 3, same as the upstream
  package (see the upstream COPYING in the tarball).

The SHA-256 was computed from the official tarball downloaded from
ftp.gnu.org. `tests/run_gnu_testsuite.sh` runs this suite against this
project's `make` binary. It does not modify the imported files.

137 script files under tests/scripts/ in categories such as features, functions, options, targets, and variables, driven by tests/run_make_tests.pl.
