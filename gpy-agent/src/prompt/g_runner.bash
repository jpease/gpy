# shellcheck shell=bash
# shellcheck disable=SC1007  # the `local s= p` form is intended
# shellcheck disable=SC2034  # read discards fields into unused names on purpose
# shellcheck disable=SC2209  # s=exit assigns the word exit, not a command
# g_runner.bash - Runner for script (G) segments: runs the scripts and the
# trigger scan under deadlines (ADR-0011).
# Bash 3.2 code only. `gpy prompt` embeds this file and runs it in one Bash
# child per due prompt (`bash -p -c "$src" gpy ARGS`, calling
# __gpy_g_scan_batch), for every shell.
# No comment in this file may hold an apostrophe: Bash 3.2 mis-parses one
# inside a process substitution.
#
# __gpy_g_batch SH [ID T_MS CWD CMD REQ N NAME...]...
#   Runs every given segment at once (at most 40 per call; more are ignored);
#   each has its own deadline T_MS (1-500). SH is the interpreter, executed
#   with argv0 sh. REQ (may be empty) runs first, with stdout discarded; CMD
#   runs only when REQ exits 0. Both run in one process group under the same
#   deadline, stdin /dev/null, stderr discarded, in CWD, or in the inherited
#   working directory when CWD is empty (so PWD never has to be in argv).
#   Environment: the base set below, then each NAME whose value is set in
#   the variable __gpy_g_v<K>_<NAME> (K is the 0-based segment index in this
#   call). Values reach the script through its environment, never through
#   argv: exec -c, then a prologue reads them on fd 3. With a clock (Bash 5)
#   the deadlines count from __gpy_g_t0 when set (epoch microseconds: when
#   the caller started the prompt), at most 200 ms back, so the start-up of
#   a runner child counts against T.
#   Prints per segment "ID US STATUS US TEXT US VARIANT RS" (US 0x1f, RS 0x1e).
#   STATUS: ok, exit (non-zero exit), req (REQ failed), timeout, cap (over
#   4096 bytes), c1 (C1 control in the text), intr (Ctrl-C). TEXT and VARIANT
#   only with ok: TEXT is line 1 with C0 and DEL stripped, not escaped;
#   VARIANT is line 2 when it matches ^[a-z0-9_]{1,32}$, else empty.
#
# __gpy_g_scan [ID NF ND NE NAME...]...
#   One child checks every segment: NF names that must exist as files and ND
#   as folders in the working directory or an ancestor (cwd-relative paths;
#   on Linux the search stops at the mount holding it), and NE extensions
#   that must match a file (not a dotfile) in the working directory. The
#   child gets 30 ms, then SIGKILL. Prints per segment "ID US
#   hit|miss|timeout RS". The ancestor walk counts levels of the physical
#   working directory, which the child resolves itself, so a caller never
#   passes PWD and a symlinked path walks the levels the `../` lookups reach.
#
# __gpy_g_scan_batch SH NW [WORD...] [DEP ID T_MS CWD CMD REQ N NAME...]...
#   The scan and the batch in one child. The NW words after NW are the
#   __gpy_g_scan arguments; with NW > 0 the scan runs first and its records
#   are printed. Then GS (0x1d), then the records of one __gpy_g_batch SH
#   call holding the segments that follow, each led by DEP: empty, or the
#   scan ID that must hit for the segment to run (a segment whose DEP did
#   not hit is dropped, and prints no record). The values stay in
#   __gpy_g_v<K>_<NAME> with K the 0-based index among all given segments;
#   they are moved to the index of each kept segment in the batch call.
#
# Process rules per run (batch): the reader takes the segments in deadline
# order, so each script group gets TERM and CONT at its own deadline (or on
# Ctrl-C), and KILL after a 50 ms grace or once it exited. The prompt never
# waits for that grace on a timeout: with Bash 3.2-4.4 the timer group sends
# the KILL; with a clock a detached killer, started at the first TERM, sends
# each group its KILL 50 ms after its deadline (after its TERM when that came
# first), so a group the reader reaches late gets KILL sooner. A producer
# whose group record misses the deadline (scheduled late on a loaded host)
# gets TERM from the reader instead, and gives its group the TERM, CONT and
# KILL after the grace itself. After a normal exit, members left in the
# group get TERM and CONT, then KILL within the grace. Records travel
# in-band ("RS TOKEN kind RS"); TOKEN is random per batch, so script output
# cannot forge one. Bash 5 reads against a clock; Bash 3.2-4.4 start one
# timer group per segment (absolute sleep path: a PATH search stats the
# working directory first, which can hang).

__gpy_g_cap=4096
__gpy_g_grace=0.05
__gpy_g_grace_us=50000
__gpy_g_lag_us=200000
__gpy_g_scan_t=0.03
__gpy_g_sleep=/bin/sleep
[[ -x $__gpy_g_sleep ]] || __gpy_g_sleep=/usr/bin/sleep
__gpy_g_clock=
[[ -n ${EPOCHREALTIME-} ]] && __gpy_g_clock=1
# Runs in the script process as `sh -c PRO SCRIPT`: reads the exports on fd 3,
# then sources the script, so $0 is the script path as with `sh SCRIPT`.
# shellcheck disable=SC2016  # the script text must stay literal for the child sh
__gpy_g_pro='__gpy_s=
while IFS= read -r __gpy_l; do __gpy_s="$__gpy_s$__gpy_l
"; done <&3
exec 3<&-
eval "$__gpy_s"
unset __gpy_s __gpy_l
. "$0"'

# Single-quote $1 for sh into __gpy_g_qv.
__gpy_g_quote() {
    local q="'" r="'\\''" v
    v=${1//"$q"/"$r"}
    __gpy_g_qv="'$v'"
}

# PATH $1 without empty, dot or relative entries into __gpy_g_qv, quoted for sh.
# Both the base PATH and a declared PATH go through here, so no declared value
# brings a relative entry back.
__gpy_g_path() {
    local p=$1: e out=
    while [[ -n $p ]]; do
        e=${p%%:*}
        p=${p#*:}
        [[ $e == /* ]] && out=${out:+$out:}$e
    done
    __gpy_g_quote "$out"
}

# The clean base environment as sh code into __gpy_g_basev: the cleaned PATH,
# then these names and every LC_* when set.
# Runs before the caller pins LC_ALL=C, so it forwards the real locale.
__gpy_g_base() {
    local s= n
    if [[ -n ${PATH+x} ]]; then
        __gpy_g_path "$PATH"
        s="export PATH=$__gpy_g_qv"$'\n'
    fi
    for n in HOME USER LOGNAME LANG TERM TZ TMPDIR "${!LC_@}"; do
        [[ -n ${!n+x} ]] || continue
        __gpy_g_quote "${!n}"
        s+="export $n=$__gpy_g_qv"$'\n'
    done
    __gpy_g_basev=$s
}

# Producer for segment $1, inside <( ): starts the group and its timer,
# then writes the records. Reads id cwd cmd req pay t tok sh of the batch.
# The payload writers are children of this producer, not of the script: a
# writer the script never reaps would stay a zombie in the group, and Linux
# counts zombies in kill -0 -PGID, so every normal exit would wait out the
# leftover grace. Fd 3 feeds CMD, fd 4 feeds REQ.
# A clock reader that reached the deadline before the p record (a producer
# scheduled late on a loaded host) has no group to signal, so it sends this
# producer TERM instead. The trap acts wherever the TERM lands: it gives the
# group TERM, CONT and KILL after the grace, or only notes it (g) while the
# group does not exist yet, which the check after the fork then picks up.
# TERM before the trap kills the producer before the group starts, so no
# script runs at all.
__gpy_g_prod() {
    local c= w= i s g= d=
    trap __gpy_g_prod_late TERM
    for ((i = 3; i < 3 + $1; i++)); do
        eval "exec $i<&-"
    done
    exec 3< <(printf '%s' "$pay")
    [[ -n $req ]] && exec 4< <(printf '%s' "$pay")
    set -m
    {
        set +m
        trap - TERM
        # builtin and no CDPATH: a cd wrapper of the user (this runs in the
        # interactive shell under Bash) must not run, nor print into a record.
        if [[ -n $cwd && $cwd != "$PWD" ]]; then
            CDPATH= builtin cd -- "$cwd" >/dev/null || exit 126
        fi
        if [[ -n $req ]]; then
            (exec -c -a sh "$sh" -c "$__gpy_g_pro" "$req" 3<&4 4<&- >/dev/null)
            # shellcheck disable=SC2181  # status of the subshell above
            if [[ $? != 0 ]]; then
                printf '\036%s q\036' "$tok"
                exit 1
            fi
        fi
        exec -c -a sh "$sh" -c "$__gpy_g_pro" "$cmd" 4<&-
    } </dev/null 2>/dev/null &
    c=$!
    [[ -n $g ]] && __gpy_g_prod_late
    if [[ -z $__gpy_g_clock ]]; then
        {
            set +m
            trap '' INT PIPE
            trap - TERM
            "$__gpy_g_sleep" "$t"
            # The t record goes first: once the script dies its producer
            # writes the r record, and an r that reaches the reader before
            # the t reports a timed-out script as exit (#163).
            printf '\036%s t\036' "$tok"
            kill -TERM -"$c"
            kill -CONT -"$c"
            "$__gpy_g_sleep" "$__gpy_g_grace"
            __gpy_g_kill_group "$c"
        } </dev/null 2>/dev/null &
        w=$!
    fi
    set +m
    trap 'printf "\036%s i\036" "$tok"; exit 130' INT
    # The reader may be gone: a failed write must not end this producer
    # before its group is dealt with.
    trap '' PIPE
    printf '\036%s p %s %s\036' "$tok" "$c" "$w"
    wait "$c"
    s=$?
    # A TERM ends that wait early (status over 128) and its trap KILLed the
    # group, so wait again to reap the script.
    if [[ -n $d ]]; then
        wait "$c"
        s=$?
    fi
    [[ -n $w ]] && kill -TERM -"$w"
    # Leftovers of a normal exit: TERM and CONT, then KILL within the grace.
    if kill -0 -"$c"; then
        kill -TERM -"$c"
        kill -CONT -"$c"
        for i in 1 2 3 4 5; do
            "$__gpy_g_sleep" 0.01
            kill -0 -"$c" || break
        done
        kill -KILL -"$c"
    fi
    printf '\036%s r %s\036' "$tok" "$s"
}

# TERM trap of __gpy_g_prod (reads its c, g and d): notes the TERM, then once
# the group exists, and only once, gives it TERM and CONT, then KILL after
# the grace.
__gpy_g_prod_late() {
    g=1
    [[ -n $c && -z $d ]] || return 0
    d=1
    kill -TERM -"$c"
    kill -CONT -"$c"
    "$__gpy_g_sleep" "$__gpy_g_grace"
    __gpy_g_kill_group "$c"
}

# KILL group $1, then again while members remain, at most five times 10 ms
# apart: a member forked while the first KILL was delivered can miss it, and
# one that ignores TERM would then outlive the deadline. Detached callers
# only: the prompt never waits for this.
__gpy_g_kill_group() {
    local n
    kill -KILL -"$1"
    for n in 1 2 3 4 5; do
        kill -0 -"$1" || return 0
        "$__gpy_g_sleep" 0.01
        kill -KILL -"$1"
    done
}

# Killer of a clock reader, inside >( ): reads "TIME PGID" lines (TIME in
# epoch microseconds, in rising order) and sends each group KILL at its TIME.
# Closes the $1 producer descriptors, so they still see their reader go.
__gpy_g_kill() {
    local i x c
    trap '' INT HUP PIPE
    for ((i = 3; i < 3 + $1; i++)); do
        eval "exec $i<&-"
    done
    exec >/dev/null
    while read -r x c; do
        i=${EPOCHREALTIME/[.,]/}
        i=$((x - 10#$i))
        if ((i > 0)); then
            printf -v x '%d.%06d' $((i / 1000000)) $((i % 1000000))
            "$__gpy_g_sleep" "$x"
        fi
        __gpy_g_kill_group "$c"
    done
}

__gpy_g_batch() {
    set +euf
    exec 2>/dev/null
    shopt -u nocasematch
    local IFS=$' \t\n'
    local sh=$1 tok=g$RANDOM$RANDOM$RANDOM
    shift
    __gpy_g_base
    local LC_ALL=C
    local k=0 m n i j id ms cwd cmd req pay ref name t start= left rem ch
    local c w f r q o sep intr= late= kf= v x y s
    local -a ids ts ord ds cs ws fs rs qs os ps
    if [[ -n $__gpy_g_clock ]]; then
        start=${EPOCHREALTIME/[.,]/}
        start=$((10#$start))
        # The caller start, when it is a plausible past instant.
        x=${__gpy_g_t0-}
        if [[ $x == [1-9]* && $x != *[!0-9]* && ${#x} -le 17 ]]; then
            x=$((start - x))
            ((x > __gpy_g_lag_us)) && x=$__gpy_g_lag_us
            ((x > 0)) && start=$((start - x))
        fi
    fi
    # Launch every producer first (one shared start), then read them in
    # deadline order, so no read outlasts the deadline of a segment still unread.
    while (($# >= 6 && k < 40)); do
        id=$1 ms=$2 cwd=$3 cmd=$4 req=$5 n=$6
        shift 6
        if [[ -n $n && $n != *[!0-9]* ]] && ((10#$n <= $#)); then :; else break; fi
        n=$((10#$n))
        pay=$__gpy_g_basev
        for ((i = 0; i < n; i++)); do
            name=$1
            shift
            [[ -n $name && $name != [0-9]* && $name != *[!A-Za-z0-9_]* ]] || continue
            ref=__gpy_g_v${k}_$name
            [[ -n ${!ref+x} ]] || continue
            if [[ $name == PATH ]]; then
                __gpy_g_path "${!ref}"
            else
                __gpy_g_quote "${!ref}"
            fi
            pay+="export $name=$__gpy_g_qv"$'\n'
        done
        ids[k]=$id
        ts[k]=0
        fs[k]=
        if [[ -n $id && $id != *[!a-z0-9_]* && -n $ms && $ms != *[!0-9]* && ${#ms} -le 3 ]] &&
            ((10#$ms >= 1 && 10#$ms <= 500)) && [[ $sh == /* && $cmd == /* ]] &&
            [[ -z $cwd || $cwd == /* ]] &&
            [[ -z $req || $req == /* ]]; then
            ts[k]=$((10#$ms))
            printf -v t '0.%03d' "${ts[k]}"
            [[ $ms == 500 ]] && t=0.5
            [[ -n $start ]] && ds[k]=$((start + ts[k] * 1000))
            eval "exec $((3 + k))< <(__gpy_g_prod $k)"
            # The producer itself, for a deadline its p record misses.
            [[ -n $__gpy_g_clock ]] && ps[k]=$!
        else
            fs[k]=x
        fi
        # ord lists the segments by deadline, equal ones in batch order.
        i=$k
        while ((i > 0)); do
            ((ts[ord[i - 1]] > ts[k])) || break
            ord[i]=${ord[i - 1]}
            i=$((i - 1))
        done
        ord[i]=$k
        k=$((k + 1))
    done
    # From here the reader notes INT itself. Bash 3.2 as a non-interactive
    # child starts <( ) with SIGINT ignored and runs this trap only after
    # read -t returns, so there a Ctrl-C ends the run at its deadline.
    trap 'intr=1' INT TERM HUP
    for ((j = 0; j < k; j++)); do
        m=${ord[j]}
        c= w= f=${fs[m]} r= q= o= sep=
        if [[ -z $f ]]; then
            rem=2 # Bash < 5: safety net only; the timer record ends the wait
            while :; do
                if [[ -n $__gpy_g_clock ]]; then
                    left=${EPOCHREALTIME/[.,]/}
                    left=$((ds[m] - 10#$left))
                    # Past the deadline: still take what is already in the pipe.
                    if ((left > 0)); then
                        printf -v rem '%d.%06d' $((left / 1000000)) $((left % 1000000))
                    else
                        rem=0.001
                    fi
                fi
                [[ -n $intr && -n $__gpy_g_clock ]] && rem=0.001
                if IFS= read -r -u $((3 + m)) -d $'\036' -n $((__gpy_g_cap + 64)) -t "$rem" ch; then
                    case $ch in
                        "$tok p "*)
                            c=${ch#"$tok p "}
                            w=${c#* }
                            c=${c%% *}
                            sep=
                            ;;
                        "$tok r "*)
                            r=${ch#"$tok r "}
                            break
                            ;;
                        "$tok q") q=1 ;;
                        "$tok t")
                            f=t
                            break
                            ;;
                        "$tok i")
                            f=i
                            break
                            ;;
                        *)
                            o+=$sep$ch
                            sep=$'\036'
                            if ((${#o} > __gpy_g_cap)); then
                                f=c
                                break
                            fi
                            ;;
                    esac
                else
                    if [[ -n $intr ]]; then f=i; else f=t; fi
                    break
                fi
            done
            [[ -n $c && $c != *[!0-9]* ]] || { c= && f=${f:-x}; }
            # Bash 3.2 runs the INT trap only once the timer record ended the read.
            [[ -n $intr && $f == t ]] && f=i
        fi
        cs[m]=$c ws[m]=$w fs[m]=$f rs[m]=$r qs[m]=$q os[m]=$o
        if [[ -z $c ]]; then
            # No p record by the deadline: the producer has not reported its
            # group yet, so it gets TERM and deals with the group itself.
            [[ -n $f && -n ${ps[m]} ]] && kill -TERM "${ps[m]}"
            continue
        fi
        if [[ -n $f && -n $__gpy_g_clock ]]; then
            kill -TERM -"$c"
            kill -CONT -"$c"
            # KILL when the grace from the deadline (or from now, when
            # earlier) ends, from a detached killer, so the prompt does not
            # wait for it. The times reach it in rising order.
            x=${EPOCHREALTIME/[.,]/}
            x=$((10#$x))
            ((x > ds[m])) && x=${ds[m]}
            if [[ -z $kf ]]; then
                kf=$((3 + k))
                eval "exec $kf> >(__gpy_g_kill $k)"
            fi
            printf '%s %s\n' "$((x + __gpy_g_grace_us))" "$c" >&"$kf"
        elif [[ -n $f && $f != t ]]; then
            # The timer KILLs a timed-out group itself.
            kill -TERM -"$c"
            kill -CONT -"$c"
            [[ -n $w ]] && kill -TERM -"$w"
            late=1
        fi
    done
    if [[ -n $late ]]; then
        "$__gpy_g_sleep" "$__gpy_g_grace"
        for ((m = 0; m < k; m++)); do
            [[ -n ${fs[m]} && -n ${cs[m]} && ${fs[m]} != t ]] && kill -KILL -"${cs[m]}"
        done
    fi
    for ((m = 0; m < k; m++)); do
        eval "exec $((3 + m))<&-"
    done 2>/dev/null
    [[ -n $kf ]] && eval "exec $kf>&-"
    # Sanitize once: cap (above), split, strip C0 and DEL, then hide on C1.
    for ((m = 0; m < k; m++)); do
        r=${rs[m]} s= x= v=
        case ${fs[m]} in
            t) s=timeout ;;
            i) s=intr ;;
            c) s=cap ;;
            x) s=exit ;;
            *)
                if [[ -n ${qs[m]} ]]; then
                    s=req
                elif [[ $r != 0 ]]; then
                    s=exit
                else
                    s=ok
                    o=${os[m]}
                    x=${o%%$'\n'*}
                    if [[ $o == *$'\n'* ]]; then
                        v=${o#*$'\n'}
                        v=${v%%$'\n'*}
                        [[ -n $v && ${#v} -le 32 && $v != *[!a-z0-9_]* ]] || v=
                    fi
                    y=
                    n=${#x}
                    for ((i = 0; i < n; i += 64)); do
                        ch=${x:i:64}
                        y+=${ch//[$'\001'-$'\037'$'\177']/}
                    done
                    x=$y
                    if [[ $x == *$'\302'[$'\200'-$'\237']* ]]; then
                        s=c1 x= v=
                    fi
                fi
                ;;
        esac
        printf '%s\037%s\037%s\037%s\036' "${ids[m]}" "$s" "$x" "$v"
    done
}

# The scan itself, in the child: one "ID US hit|miss RS" per segment, then
# "Z" and GS once complete. Paths are relative to the working directory,
# whose physical path sets how many levels the ancestor walk climbs.
__gpy_g_scan_body() {
    local pwd=$PWD mr=/ rest a b c d mp e id nf nd ne i res n f r
    CDPATH= builtin cd -P . >/dev/null 2>&1 && pwd=$PWD
    if [[ -r /proc/self/mountinfo ]]; then
        while read -r a b c d mp e; do
            case $mp in *\\*) printf -v mp '%b' "$mp" ;; esac
            case $pwd/ in "$mp"/*) ((${#mp} > ${#mr})) && mr=$mp ;; esac
        done </proc/self/mountinfo
    fi
    rest=${pwd#"${mr%/}"}
    shopt -s nullglob
    shopt -u failglob nocaseglob dotglob
    unset GLOBIGNORE
    while (($# >= 4)); do
        id=$1 nf=$2 nd=$3 ne=$4
        shift 4
        res=hit
        for ((i = 0; i < nf + nd; i++)); do
            n=$1
            shift
            [[ $res == hit ]] || continue
            r= f=$rest
            while :; do
                if ((i < nf)); then
                    [[ -f $r$n ]] && break
                else
                    [[ -d $r$n ]] && break
                fi
                [[ -n $f ]] || {
                    res=miss
                    break
                }
                f=${f%/*}
                r=../$r
            done
        done
        for ((i = 0; i < ne; i++)); do
            n=$1
            shift
            [[ $res == hit ]] || continue
            r=
            for f in *."$n"; do
                if [[ -f $f ]]; then
                    r=1
                    break
                fi
            done
            [[ -n $r ]] || res=miss
        done
        printf '%s\037%s\036' "$id" "$res"
    done
    printf 'Z\035'
}

__gpy_g_scan() {
    set +euf
    exec 2>/dev/null
    local IFS=$' \t\n'
    local LC_ALL=C
    local body= pid= late= c w nf nd ne id
    if ((BASH_VERSINFO[0] >= 4)); then
        # The child names itself, so a stale $! is never signalled.
        exec 3< <(
            printf '%s\n' "$BASHPID"
            __gpy_g_scan_body "$@"
        )
        IFS= read -r -t "$__gpy_g_scan_t" -u 3 pid || late=1
        IFS= read -r -d $'\035' -t "$__gpy_g_scan_t" -u 3 body || body=${body%Z}
        # The PID line came after its own read gave up: it leads the records.
        if [[ -n $late && $body == *$'\n'* ]]; then
            pid+=${body%%$'\n'*}
            body=${body#*$'\n'}
        fi
        if [[ $body != *Z ]]; then
            [[ -n $pid && $pid != *[!0-9]* ]] && kill -KILL "$pid"
            body=
        fi
    else
        # Bash 3.2 has only whole-second read -t: the child races the scan
        # against an absolute sleep; read -t 1 is the safety net.
        exec 3< <(
            __gpy_g_scan_body "$@" &
            c=$!
            (
                "$__gpy_g_sleep" "$__gpy_g_scan_t"
                kill -KILL "$c"
            ) &
            w=$!
            wait "$c"
            kill "$w"
            printf '\035'
        )
        IFS= read -r -d $'\035' -t 1 -u 3 body || body=
        [[ $body == *Z ]] || body=
    fi
    exec 3<&-
    if [[ -n $body ]]; then
        printf '%s' "${body%Z}"
        return 0
    fi
    while (($# >= 4)); do
        id=$1 nf=$2 nd=$3 ne=$4
        shift 4
        [[ $nf$nd$ne != *[!0-9]* ]] || return 0
        shift $((nf + nd + ne))
        printf '%s\037timeout\036' "$id"
    done
}

__gpy_g_scan_batch() {
    set +euf
    local IFS=$' \t\n'
    local sh=$1 nw=$2 res= rec hits=' ' dep n k=0 j=0 name src dst
    local -a scan args
    [[ -n $nw && $nw != *[!0-9]* && ${#nw} -le 6 ]] || return 0
    shift 2
    nw=$((10#$nw))
    ((nw <= $#)) || return 0
    scan=("${@:1:nw}")
    shift "$nw"
    if ((nw > 0)); then
        res=$(__gpy_g_scan "${scan[@]}")
        printf '%s' "$res"
        while [[ $res == *$'\036'* ]]; do
            rec=${res%%$'\036'*}
            res=${res#*$'\036'}
            [[ $rec == *$'\037'hit ]] && hits+="${rec%%$'\037'*} "
        done
    fi
    printf '\035'
    while (($# >= 7)); do
        dep=$1 n=$7
        [[ -n $n && $n != *[!0-9]* && ${#n} -le 6 ]] || break
        n=$((10#$n))
        ((n <= $# - 7)) || break
        if [[ -z $dep || $hits == *" $dep "* ]]; then
            args+=("${@:2:6+n}")
            # Earlier indices are free once read: K only grows, J <= K.
            for name in "${@:8:n}"; do
                [[ -n $name && $name != [0-9]* && $name != *[!A-Za-z0-9_]* ]] || continue
                src=__gpy_g_v${k}_$name dst=__gpy_g_v${j}_$name
                [[ $src == "$dst" ]] && continue
                if [[ -n ${!src+x} ]]; then
                    printf -v "$dst" '%s' "${!src}"
                else
                    unset "$dst"
                fi
            done
            j=$((j + 1))
        fi
        shift $((7 + n))
        k=$((k + 1))
    done
    ((j > 0)) && __gpy_g_batch "$sh" "${args[@]}"
    return 0
}
