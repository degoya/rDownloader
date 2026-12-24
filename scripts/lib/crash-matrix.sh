#!/usr/bin/env bash
# shellcheck shell=bash
#
# The crash and restart matrix from scripts/lib/crash-matrix.list (RD-191-09), whose header states
# the rules: the nextest runs, and the crates whose change at branch level calls for them.
# Sourced by scripts/check.sh and by the `crash-matrix` job of .github/workflows/ci.yml; both
# expect the working directory at the checkout root.
#
#   source scripts/lib/crash-matrix.sh
#   rd_crash_matrix_runs [pkg…] # the one run's nextest arguments, one line (RD-1560-29): every
#                               # row's feature, package and tests; only the named packages' rows
#                               # when some are named (check.sh --full per crate, RD-1150-06)
#   rd_crash_matrix_binaries pkg # the integration binaries of pkg the shared filter can reach
#   rd_crash_matrix_triggers    # the crates that own crash points, one per line, sorted
#   rd_crash_matrix_ci          # ci-crash-matrix.yml's step: the run, to its end

RD_CRASH_MATRIX_LIST="${RD_CRASH_MATRIX_LIST:-scripts/lib/crash-matrix.list}"

# The rows of the list: `<package> [<selection>]`, comments and blank lines removed.
rd_crash_matrix_rows() {
    grep -vE '^[[:space:]]*(#|$)' "$RD_CRASH_MATRIX_LIST"
}

# The shared run's selection (RD-1120-08): only the tests the feature turns on, not the listed
# crates' whole suites a second time — 1698 tests where about 45 change with it. A test behind
# `failpoints` carries `crash` in its path (its binary, module or name; rd-core's own cases sit in
# `failpoint`), which scripts/tests/crash-matrix.sh holds every listed crate to. One word, no
# space and no quote: the callers split the line on blanks.
RD_CRASH_MATRIX_FILTER='binary(/crash/)|test(/crash|failpoint/)'

# One run, one build (RD-1560-29). Three runs built the graph three times for 65 tests — on
# Windows 14m42 + 10m47 + 1m53 against 22 s of testing — because each selection unifies the
# third-party features differently (RD-1270-13: the rd-api run 14 crates, the rd-db run 49). The
# union of the features is sound: every `failpoints` feature only forwards to rd-core's (rd-api's
# through rd-api-admin's), and an unarmed crash point is inert — `failpoint!` returns only for a
# point a test armed in its own process (rd_core::failpoint); rd-core's was on in all three runs
# already. The `test-support` features the dev-dependencies switch on (rd-api-core, rd-authn,
# rd-plugin-host, rd-db) only add hooks, and no code is behind `not(feature = …)` of either but
# failpoint.rs's empty macro. Every row's package is selected, so cargo accepts each
# `<pkg>/failpoints`.
#
# What is built is held to what can run: the libraries' own tests (`--lib`) and, by `--test`,
# the integration binaries a row names or, for a row without a selection, those of its package the
# shared filter can reach (rd_crash_matrix_binaries) — not rd-api's other five suites. The
# filterset keeps each row to its own tests: the shared filter in the packages without a
# selection; a row's `--test` binaries (none: its library) and its test-name words in its own
# package. A selection holds `--test <binary>` and test-name words, nothing else.
# shellcheck disable=SC2120 # lib/check-tests.sh names the packages, ci.yml and the tests none
rd_crash_matrix_runs() {
    local package selection word features="" packages="" shared="" rows="" filter scope names
    local only=" $* " i
    local -a words targets=()
    while read -r package selection; do
        [[ $# -eq 0 || "$only" == *" $package "* ]] || continue
        features+="${features:+,}$package/failpoints"
        packages+="${packages:+ }-p $package"
        if [[ -z "$selection" ]]; then
            shared+="${shared:+|}package(=$package)"
            mapfile -t -O "${#targets[@]}" targets < <(rd_crash_matrix_binaries "$package")
            continue
        fi
        scope="" names=""
        read -r -a words <<< "$selection"
        for ((i = 0; i < ${#words[@]}; i++)); do
            word="${words[i]}"
            if [[ "$word" == --test && -n "${words[i + 1]:-}" ]]; then
                i=$((i + 1))
                scope+="${scope:+|}binary(=${words[i]})"
                targets+=("${words[i]}")
            elif [[ "$word" == -* ]]; then
                echo "crash-matrix.list: $package: '$word' is no selection (--test <binary> or a test name)" >&2
                return 1
            else
                names+="${names:+|}test(~$word)"
            fi
        done
        rows+="${rows:+|}(package(=$package)&(${scope:-kind(=lib)})${names:+&($names)})"
    done < <(rd_crash_matrix_rows)
    [[ -n "$packages" ]] || return 0
    filter="$rows"
    [[ -z "$shared" ]] || filter="(($shared)&($RD_CRASH_MATRIX_FILTER))${rows:+|$rows}"
    mapfile -t targets < <(printf '%s\n' ${targets[@]+"${targets[@]}"} | awk 'NF && !seen[$0]++')
    printf '%s' "--features $features $packages --lib"
    [[ ${#targets[@]} -eq 0 ]] || printf ' --test %s' "${targets[@]}"
    printf '%s\n' " -E $filter"
}

# The integration binaries of package $1 the shared filter can reach, one name per line: each
# whose name carries `crash`, or one of whose files carries `crash` or `failpoint` — a test's name
# and every module on its path stand in its sources, so the filter selects no test that is not
# built. Rust code under tests/ outside every binary (support/, common/) that carries either word
# makes every binary of the package count. Binaries are `tests/<name>.rs` and
# `tests/<name>/main.rs`, cargo's defaults: scripts/tests/crash-matrix.sh holds that no listed
# crate declares a `[[test]]` of its own.
rd_crash_matrix_binaries() {
    local dir="crates/$1/tests" entry name every=0
    local -a names=() files
    [[ -d "$dir" ]] || return 0
    for entry in "$dir"/*; do
        name="${entry##*/}"
        if [[ -f "$entry" && "$name" == *.rs ]]; then
            names+=("${name%.rs}")
        elif [[ -f "$entry/main.rs" && ! -f "$entry.rs" ]]; then
            names+=("$name")
        elif [[ -d "$entry" && ! -f "$entry.rs" ]] \
            && grep -rqE --include='*.rs' 'crash|failpoint' "$entry"; then
            every=1
        fi
    done
    for name in ${names[@]+"${names[@]}"}; do
        files=()
        [[ ! -f "$dir/$name.rs" ]] || files+=("$dir/$name.rs")
        [[ ! -d "$dir/$name" ]] || files+=("$dir/$name")
        if ((every)) || [[ "$name" == *crash* ]] \
            || grep -rqE --include='*.rs' 'crash|failpoint' "${files[@]}"; then
            printf '%s\n' "$name"
        fi
    done
}

# The tests behind `failpoints` in the shared run's crates that RD_CRASH_MATRIX_FILTER would not
# select, one `<file>: <item>` per line; nothing when every one carries `crash` (or rd-core's
# `failpoint`). Read from the sources: a test file gated as a whole by its binary's name, a gated
# `mod` or `#[test]` function by its name or its file's (a crate root's names nothing).
rd_crash_matrix_unfiltered() {
    local package selection directory file binary
    while read -r package selection; do
        [[ -z "$selection" ]] || continue
        for directory in "crates/$package/src" "crates/$package/tests"; do
            [[ -d "$directory" ]] || continue
            while IFS= read -r file; do
                if [[ "$file" == crates/"$package"/tests/* ]] \
                    && grep -qE '^#!\[cfg\((all\()?(test, )?feature = "failpoints"' "$file"; then
                    binary="${file#crates/"$package"/tests/}"
                    binary="${binary%%/*}"
                    [[ "${binary%.rs}" =~ crash ]] || printf '%s: the whole file\n' "$file"
                    continue
                fi
                awk -v file="$file" '
                    function reset() { gated = 0; scoped = 0; is_test = 0 }
                    BEGIN { reset(); stem = file; sub(/.*\//, "", stem) }
                    /^[[:space:]]*#\[cfg\(/ && /feature = "failpoints"/ && !/not\(feature/ {
                        gated = 1; scoped = /test/; next
                    }
                    /^[[:space:]]*#\[(tokio::)?test/ { is_test = 1; next }
                    /^[[:space:]]*(#\[|\/\/)/ { next }
                    gated {
                        name = ""
                        if (match($0, /mod [a-z0-9_]+/) && scoped) name = substr($0, RSTART + 4, RLENGTH - 4)
                        else if (is_test && match($0, /fn [a-z0-9_]+/)) name = substr($0, RSTART + 3, RLENGTH - 3)
                        # The file names a module of the path too, unless it is a crate root.
                        if (name != "" && name !~ /crash|failpoint/ \
                            && (stem ~ /^(lib|main|mod)\.rs$/ || stem !~ /crash|failpoint/)) {
                            print file ": " name
                        }
                    }
                    { reset() }
                ' "$file"
            done < <(find "$directory" -name '*.rs' | LC_ALL=C sort)
        done
    done < <(rd_crash_matrix_rows)
}

# The `failpoints` feature list of package $1, one entry per line (`rd-core/failpoints`).
rd_crash_matrix_feature() {
    sed -n 's/^failpoints *= *\[\(.*\)\]/\1/p' "crates/$1/Cargo.toml" | tr ',' '\n' \
        | sed 's/[" ]//g; /^$/d'
}

# A package owns crash points when its feature turns rd-core's on (rd-core itself does); one run
# with a selection may only drive another crate's points, which its feature forwards to: rd-api's
# turns on rd-api-admin's, whose points the admin suite drives. Both kinds count.
rd_crash_matrix_triggers() {
    local package selection entry
    while read -r package selection; do
        if [[ "$package" == rd-core ]] || rd_crash_matrix_feature "$package" | grep -qx 'rd-core/failpoints'; then
            printf '%s\n' "$package"
        fi
        while read -r entry; do
            [[ "$entry" == rd-core/failpoints ]] || printf '%s\n' "${entry%/failpoints}"
        done < <(rd_crash_matrix_feature "$package")
    done < <(rd_crash_matrix_rows) | LC_ALL=C sort -u
}

# The run under nextest's `ci` profile, as the `crash-matrix` job of ci-crash-matrix.yml runs it:
# `-P ci` like `rust`'s tests, since that job builds no components either, to its end, and the
# flaky cases of its JUnit report as warnings (RD-191-09). Fails when the run failed.
#
# On Windows rd-capture is selected beside the listed crates (RD-1660-07). That job restores the
# cache of `rust`, which builds `--workspace` in one go there, and cargo unifies features over the
# selected packages: only rd-capture asks `windows` and `windows-sys` for its features, and without
# them 89 third-party units, tokio and wasmtime among them, were built a second time. It has no
# library and no test of a listed binary's name, so nothing of it is built or run. Linux tests in
# groups and gains nothing by it.
rd_crash_matrix_ci() {
    local line python failed=0
    local -a run
    line="$(rd_crash_matrix_runs)" || return 1
    read -r -a run <<< "${line}"
    [[ "${RUNNER_OS:-}" != Windows ]] || run+=(-p rd-capture)
    python="$(command -v python3 || command -v python)"
    # A run that fails before writing its report must not leave a restored one.
    rm -f target/nextest/ci/junit.xml
    cargo nextest run -P ci --no-fail-fast "${run[@]}" || failed=1
    "${python}" scripts/lib/junit-flaky.py target/nextest/ci/junit.xml
    return "${failed}"
}
