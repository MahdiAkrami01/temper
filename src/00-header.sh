#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# temper - set up, secure and tune a fresh Linux server
# Copyright (C) 2026 temper contributors
#
# This program is free software: you can redistribute it and/or modify it under
# the terms of the GNU Affero General Public License as published by the Free
# Software Foundation, either version 3 of the License, or (at your option) any
# later version.
#
# This program is distributed in the hope that it will be useful, but WITHOUT
# ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS
# FOR A PARTICULAR PURPOSE. See the GNU Affero General Public License for more
# details.
#
# You should have received a copy of the GNU Affero General Public License
# along with this program. If not, see <https://www.gnu.org/licenses/>.
#
# Repository : https://github.com/MahdiAkrami01/temper
# License    : AGPL-3.0-or-later
#
# This file is part of the temper source tree. The distributed single-file
# executable is assembled by scripts/build.sh - do not edit dist/temper.sh.

set -euo pipefail
umask 022

# shellcheck disable=SC2034  # consumed by sourced/bundled fragments

TEMPER_VERSION="__TEMPER_VERSION__"
TEMPER_PROGRAM="temper"
export TEMPER_VERSION TEMPER_PROGRAM
