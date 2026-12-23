#!/usr/bin/env zsh
# tests/zsh/e2e_ci_state_repaint.test.zsh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# CI state in an idle Zsh prompt (#236), with a fake `gh` in place of GitHub.
#
# Nothing in the repository changes when CI finishes, so only the agent's own
# poll can tell. This drives `zsh -i` on a pty against a real agent and
# asserts, with no keystroke sent:
#   (a) the running icon appears once the fake reports a queued check,
#   (b) it becomes the passed icon after the fake reports success, within the
#       20 s poll of a running commit.
#
# Expected runtime: ~30 seconds

ROOT=${0:a:h:h:h}
emulate sh -c '. "$ROOT/tests/lib/shell_e2e.sh"'

shell_e2e_init "$ROOT"

shell_e2e_text_config '"directory", "git"'
printf '\n[git]\nci_enabled = true\n' >>"$XDG_CONFIG_HOME/gpy/config.toml"

# The fake prints whatever ci-reply holds; the agent inherits this PATH.
mkdir -p "$SHELL_E2E_ROOT/fake-bin"
printf '#!/bin/sh\n[ "$1" = auth ] && exit 0\ncat "%s"\n' "$SHELL_E2E_ROOT/ci-reply" >"$SHELL_E2E_ROOT/fake-bin/gh"
chmod +x "$SHELL_E2E_ROOT/fake-bin/gh"
export PATH="$SHELL_E2E_ROOT/fake-bin:$PATH"
ci_reports() {
    printf '{"data":{"repository":{"object":{"statusCheckRollup":{"contexts":{"checkRunCountsByState":[{"state":"%s","count":1}],"statusContextCountsByState":[]}}}}}}' "$1" >"$SHELL_E2E_ROOT/ci-reply.new"
    mv "$SHELL_E2E_ROOT/ci-reply.new" "$SHELL_E2E_ROOT/ci-reply"
}
ci_reports QUEUED
git -C "$SHELL_E2E_REPO" remote add origin https://github.com/owner/name.git

shell_e2e_start_agent || exit 1
export GPY_AGENT_ENABLED=1
export GPY_AGENT_SUPERVISOR_ENABLED=1
cd "$SHELL_E2E_REPO" || exit 1
shell_e2e_spawn_client zsh "$ROOT" || { shell_e2e_dump_transcript; exit 1; }

off="$(shell_e2e_wait_for '●' 15)" || { fail "no running icon within 15 s"; shell_e2e_dump_transcript; exit 1; }
pass "the idle prompt shows the running icon"

ci_reports SUCCESS
if shell_e2e_wait_for '✓' 40 "$off" >/dev/null; then
    pass "Running to Passed repainted the idle prompt, no keystroke sent"
else
    fail "no keystroke-free repaint with the passed icon within 40 s"
fi

shell_e2e_send 'exit\r'
if [ "$failures" -gt 0 ]; then
    shell_e2e_dump_transcript
fi
test_finish "zsh CI state repaints an idle prompt"
