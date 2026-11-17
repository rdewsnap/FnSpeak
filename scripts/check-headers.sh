#!/usr/bin/env bash
# Copyright (C) 2026 Ryan Dewsnap
# SPDX-License-Identifier: AGPL-3.0-or-later

# Fail if a tracked source file is missing its licence header. See STYLE.md.
#
#   scripts/check-headers.sh
set -euo pipefail

cd "$(dirname "$0")/.."
missing=0
while IFS= read -r file; do
    if ! head -n 4 "$file" | grep -q "SPDX-License-Identifier: AGPL-3.0-or-later"; then
        echo "missing licence header: $file"
        missing=1
    fi
done < <(git ls-files '*.rs' '*.swift' '*.py' '*.sh' '*.m' '*.h')

if [[ "$missing" == 1 ]]; then
    echo
    echo "Start each file with these two lines, after any shebang:"
    echo "  Copyright (C) <year> Ryan Dewsnap"
    echo "  SPDX-License-Identifier: AGPL-3.0-or-later"
    exit 1
fi
echo "all source files have a licence header"
