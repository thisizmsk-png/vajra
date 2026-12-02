#!/bin/sh
# A stand-in for a classic run that stops at a Claude Code permission prompt (P-01). It draws the prompt the way the
# real one is drawn, waits for one line of keys, and says what it got. No network, no files written.
printf 'Working on task t1\n'
printf '\033[1m Bash command \033[0m\n'
printf '   git push origin feature\n'
printf ' Do you want to proceed?\n'
printf ' \342\235\257 1. Yes\n'
printf '   2. Yes, and do not ask again for git push commands\n'
printf '   3. No, and tell Claude what to do differently (esc)\n'
IFS= read -r answer
printf 'answered: %s\n' "$answer"
sleep 30
