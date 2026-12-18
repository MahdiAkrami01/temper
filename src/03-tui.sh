# shellcheck shell=bash
# ---------------------------------------------------------------------------
# 03-tui.sh - whiptail TUI engine (dark theme) + pure-Bash ANSI fallback
# ---------------------------------------------------------------------------

TUI_ENGINE="ansi"
TUI_HEIGHT=22
TUI_WIDTH=80
TUI_TEXT_WIDTH=72
TUI_BACKTITLE=""

tui_init() {
  TUI_ENGINE="ansi"
  if have whiptail; then
    TUI_ENGINE="whiptail"
  elif [ -t 0 ] && [ -t 1 ]; then
    local ans=""
    printf '\nwhiptail is not installed. Install it now for the full TUI? [Y/n] '
    IFS= read -r ans || true
    case "${ans:-y}" in
      n | N | no | NO) ;;
      *)
        if [ "$(id -u)" -eq 0 ]; then
          pm_refresh || true
          case "$PKG_MGR" in
            apt) pm_install whiptail || true ;;
            dnf) pm_install newt || true ;;
          esac
          if have whiptail; then
            TUI_ENGINE="whiptail"
          fi
        else
          log_warn "Not running as root; cannot install whiptail. Using ANSI fallback."
        fi
        ;;
    esac
  fi
  if [ "$TUI_ENGINE" = "whiptail" ]; then
    export NEWT_COLORS='root=lightgray,black:window=white,black:border=cyan,black:shadow=black,black:title=cyan,black:roottext=lightgray,black:textbox=white,black:button=black,cyan:actbutton=black,brightcyan:compactbutton=lightgray,black:checkbox=white,black:actcheckbox=black,cyan:listbox=white,black:actlistbox=black,brightcyan:sellistbox=black,brightcyan:actsellistbox=black,cyan:emptytree=gray,black'
    # Adapt the dialog size to the real terminal so labels are not clipped on
    # wide terminals while staying usable on an 80x24 console.
    local cols="" lines="" tty_size=""
    if have tput; then
      cols=$(tput cols 2>/dev/null || true)
      lines=$(tput lines 2>/dev/null || true)
    fi
    if { [ -z "$cols" ] || [ -z "$lines" ]; } && have stty; then
      tty_size=$(stty size 2>/dev/null || true)
      if [[ "$tty_size" =~ ^[0-9]+[[:space:]][0-9]+$ ]]; then
        lines="${tty_size%% *}"
        cols="${tty_size##* }"
      fi
    fi
    if [[ "$cols" =~ ^[0-9]+$ ]] && [ "$cols" -ge 80 ]; then
      if [ "$cols" -gt 100 ]; then cols=100; fi
      TUI_WIDTH="$cols"
    fi
    if [[ "$lines" =~ ^[0-9]+$ ]] && [ "$lines" -ge 24 ]; then
      TUI_HEIGHT=$((lines - 2))
      if [ "$TUI_HEIGHT" -gt 30 ]; then TUI_HEIGHT=30; fi
    fi
    TUI_TEXT_WIDTH=$((TUI_WIDTH - 12))
    if [ "$TUI_TEXT_WIDTH" -lt 40 ]; then
      TUI_TEXT_WIDTH=40
    fi
  fi
  tui_refresh_backtitle
  log_debug "TUI engine: $TUI_ENGINE (${TUI_WIDTH}x${TUI_HEIGHT})"
}

# Context line shown on top of every whiptail dialog.
tui_refresh_backtitle() {
  local proxy_badge="OFF" host=""
  if declare -F proxy_badge_text >/dev/null 2>&1; then
    proxy_badge=$(proxy_badge_text 2>/dev/null || true)
    [ -n "$proxy_badge" ] || proxy_badge="OFF"
  fi
  host=$(hostname 2>/dev/null || printf 'unknown')
  TUI_BACKTITLE=" temper ${TEMPER_VERSION} | ${OS_ID:-linux}${OS_VERSION_ID:+ ${OS_VERSION_ID}} | Proxy: ${proxy_badge} | Host: ${host} "
}

# Echo "on" when the given value is truthy, otherwise "off" (for checklists).
tui_state() {
  if is_true "${1:-0}"; then
    printf 'on'
  else
    printf 'off'
  fi
}

# Echo "yes" / "no" for a boolean-ish value (for tui_yesno defaults).
tui_def_bool() {
  if is_true "${1:-0}"; then
    printf 'yes'
  else
    printf 'no'
  fi
}

# tui_ask_bool <variable-name> <title> <text> <yes|no>
# Sets the named variable to 1 (yes) or 0 (no). Returns 2 when cancelled.
tui_ask_bool() {
  local var="$1"
  local title="$2"
  local text="$3"
  local default="${4:-yes}"
  local rc=0
  tui_yesno "$title" "$text" "$default" || rc=$?
  if [ "$rc" -eq 2 ]; then
    return 2
  fi
  if [ "$rc" -eq 0 ]; then
    printf -v "$var" '%s' 1
  else
    printf -v "$var" '%s' 0
  fi
  return 0
}

# Pick a snug dialog height/width for a block of text. Echoes "height width".
tui_dimensions() {
  local text="$1"
  local min_height="${2:-8}"
  local lines longest height width
  lines=$(printf '%s\n' "$text" | awk 'END { print (NR > 0 ? NR : 1) }')
  longest=$(printf '%s\n' "$text" | awk '{ if (length($0) > m) m = length($0) } END { print m + 0 }')
  height=$((lines + 5))
  if [ "$height" -lt "$min_height" ]; then height="$min_height"; fi
  if [ "$height" -gt "$TUI_HEIGHT" ]; then height="$TUI_HEIGHT"; fi
  width=$((longest + 6))
  if [ "$width" -lt 44 ]; then width=44; fi
  if [ "$width" -gt "$TUI_WIDTH" ]; then width="$TUI_WIDTH"; fi
  printf '%s %s' "$height" "$width"
}

# Wrap prompt text so whiptail never clips long lines.
tui_wrap_text() {
  local text="$1"
  local width="${2:-$TUI_TEXT_WIDTH}"
  if have fold; then
    printf '%s' "$text" | fold -s -w "$width"
  else
    printf '%s' "$text"
  fi
}

tui_line_count() {
  local text="$1"
  printf '%s\n' "$text" | awk 'END { print (NR > 0 ? NR : 1) }'
}

# --- whiptail / ANSI primitives ---------------------------------------------
# All ANSI fallbacks draw their UI on stderr and emit results on stdout, so
# command substitution captures only the chosen value.

tui_msgbox() {
  local title="$1"
  local text="$2"
  if [ "$TUI_ENGINE" = "whiptail" ]; then
    # Note: no --scrolltext here on purpose - with a scrollable textbox whiptail
    # moves focus away from <Ok> and a plain Enter no longer dismisses the box.
    local wrapped dims box_h box_w
    wrapped=$(tui_wrap_text "$text")
    dims=$(tui_dimensions "$wrapped" 8)
    box_h="${dims% *}"
    box_w="${dims#* }"
    whiptail --backtitle "$TUI_BACKTITLE" --title "$title" --msgbox "${wrapped}"$'\n' "$box_h" "$box_w" 3>&1 1>&2 2>&3 || true
  else
    {
      printf '\n============================================================\n'
      printf '  %s\n' "$title"
      printf '============================================================\n'
      printf '%s\n\n' "$text"
      printf 'Press Enter to continue...'
    } >&2
    IFS= read -r _ || true
  fi
}

# Show long text (system info / execution plan) in readable pages so nothing is
# clipped by the finite msgbox height. Each page is dismissed with Enter.
tui_show_text_paged() {
  local title="$1"
  local text="$2"
  local page_size=$((TUI_HEIGHT - 8))
  if [ "$page_size" -lt 8 ]; then
    page_size=8
  fi
  local wrapped=""
  if have fold; then
    wrapped=$(printf '%s' "$text" | fold -s -w "$TUI_TEXT_WIDTH" || true)
  else
    wrapped="$text"
  fi
  local -a lines=()
  local line
  while IFS= read -r line; do
    lines+=("$line")
  done <<<"$wrapped"
  local total="${#lines[@]}"
  local idx=0 page_num=1 pages=1
  if [ "$total" -gt 0 ]; then
    pages=$(((total + page_size - 1) / page_size))
  fi
  while :; do
    local chunk="" i end=$((idx + page_size))
    if [ "$end" -gt "$total" ]; then
      end="$total"
    fi
    for ((i = idx; i < end; i++)); do
      chunk+="${lines[$i]}"$'\n'
    done
    if [ -z "$chunk" ]; then
      chunk="(no details)"
    fi
    local page_title="$title"
    if [ "$pages" -gt 1 ]; then
      page_title="${title} (page ${page_num}/${pages})"
    fi
    tui_msgbox "$page_title" "$chunk"
    idx="$end"
    page_num=$((page_num + 1))
    if [ "$idx" -ge "$total" ]; then
      break
    fi
  done
  return 0
}

# Returns 0 = yes, 1 = no, 2 = cancelled (ESC)
tui_yesno() {
  local title="$1"
  local text="$2"
  local default="${3:-yes}"
  if [ "$TUI_ENGINE" = "whiptail" ]; then
    local -a extra=()
    if [ "$default" = "no" ]; then
      extra+=(--defaultno)
    fi
    local wrapped rc=0 dims box_h box_w
    wrapped=$(tui_wrap_text "$text")
    dims=$(tui_dimensions "$wrapped" 9)
    box_h="${dims% *}"
    box_w="${dims#* }"
    whiptail --backtitle "$TUI_BACKTITLE" --title "$title" "${extra[@]}" --yesno "${wrapped}"$'\n' "$box_h" "$box_w" 3>&1 1>&2 2>&3 || rc=$?
    if [ "$rc" -eq 0 ]; then
      return 0
    elif [ "$rc" -eq 1 ]; then
      return 1
    fi
    return 2
  fi
  local ans="" prompt="[Y/n]"
  if [ "$default" = "no" ]; then
    prompt="[y/N]"
  fi
  while true; do
    {
      printf '\n--- %s ---\n%s\n%s ' "$title" "$text" "$prompt"
    } >&2
    IFS= read -r ans || return 2
    ans="${ans:-$default}"
    case "$ans" in
      y | Y | yes | YES | Yes) return 0 ;;
      n | N | no | NO | No) return 1 ;;
      *) printf 'Please answer yes or no.\n' >&2 ;;
    esac
  done
}

# Echoes the entered value. Returns 0 on OK, 2 on cancel.
tui_inputbox() {
  local title="$1"
  local prompt="$2"
  local default="${3:-}"
  if [ "$TUI_ENGINE" = "whiptail" ]; then
    local wrapped result="" dims box_h box_w
    wrapped=$(tui_wrap_text "$prompt")
    dims=$(tui_dimensions "${wrapped}$(printf '\n%s' "$default")" 9)
    box_h="${dims% *}"
    box_w="${dims#* }"
    if result=$(whiptail --backtitle "$TUI_BACKTITLE" --title "$title" --inputbox "${wrapped}"$'\n' "$box_h" "$box_w" "$default" 3>&1 1>&2 2>&3); then
      printf '%s\n' "$result"
      return 0
    fi
    return 2
  fi
  local ans=""
  {
    printf '\n--- %s ---\n%s\n' "$title" "$prompt"
    if [ -n "$default" ]; then
      printf 'Default: %s\n' "$default"
    fi
    printf '> '
  } >&2
  IFS= read -r ans || return 2
  if [ -z "$ans" ]; then
    ans="$default"
  fi
  printf '%s\n' "$ans"
  return 0
}

# Echoes the entered secret. Returns 0 on OK, 2 on cancel.
tui_passwordbox() {
  local title="$1"
  local prompt="$2"
  if [ "$TUI_ENGINE" = "whiptail" ]; then
    local wrapped result="" dims box_h box_w
    wrapped=$(tui_wrap_text "$prompt")
    dims=$(tui_dimensions "$wrapped" 9)
    box_h="${dims% *}"
    box_w="${dims#* }"
    if result=$(whiptail --backtitle "$TUI_BACKTITLE" --title "$title" --passwordbox "${wrapped}"$'\n' "$box_h" "$box_w" 3>&1 1>&2 2>&3); then
      printf '%s\n' "$result"
      return 0
    fi
    return 2
  fi
  local ans=""
  {
    printf '\n--- %s ---\n%s\n> ' "$title" "$prompt"
  } >&2
  IFS= read -r -s ans || return 2
  printf '\n' >&2
  printf '%s\n' "$ans"
  return 0
}

# tui_checklist <title> <prompt> <tag> <item> <on|off> [<tag> <item> <state> ...]
# Echoes selected tags, one per line. Returns 0 on OK, 2 on cancel.
tui_checklist() {
  local title="$1"
  local prompt="$2"
  shift 2
  if [ "$TUI_ENGINE" = "whiptail" ]; then
    local -a args=()
    local count=0
    while [ "$#" -ge 3 ]; do
      args+=("$1" "$2" "$3")
      shift 3
      count=$((count + 1))
    done
    [ "$count" -gt 0 ] || return 2
    local wrapped_prompt prompt_lines avail list_height height
    wrapped_prompt=$(tui_wrap_text "$prompt")
    prompt_lines=$(tui_line_count "$wrapped_prompt")
    avail=$((TUI_HEIGHT - prompt_lines - 8))
    if [ "$avail" -lt 3 ]; then
      avail=3
    fi
    list_height="$count"
    if [ "$list_height" -gt "$avail" ]; then
      list_height="$avail"
    fi
    if [ "$list_height" -gt 14 ]; then
      list_height=14
    fi
    height=$((list_height + prompt_lines + 8))
    if [ "$height" -gt "$TUI_HEIGHT" ]; then
      height="$TUI_HEIGHT"
    fi
    local result=""
    if result=$(whiptail --separate-output --backtitle "$TUI_BACKTITLE" --title "$title" --checklist "${wrapped_prompt}"$'\n' "$height" "$TUI_WIDTH" "$list_height" "${args[@]}" 3>&1 1>&2 2>&3); then
      printf '%s\n' "$result"
      return 0
    fi
    return 2
  fi
  local -a tags=()
  local -a items=()
  local -a states=()
  while [ "$#" -ge 3 ]; do
    tags+=("$1")
    items+=("$2")
    states+=("$3")
    shift 3
  done
  local n="${#tags[@]}"
  [ "$n" -gt 0 ] || return 2
  local input="" i idx
  while true; do
    {
      printf '\n=== %s ===\n%s\n\n' "$title" "$prompt"
      for ((i = 0; i < n; i++)); do
        if [ "${states[$i]}" = "on" ]; then
          printf '  [x] %2d) %-11s %s\n' "$((i + 1))" "${tags[$i]}" "${items[$i]}"
        else
          printf '  [ ] %2d) %-11s %s\n' "$((i + 1))" "${tags[$i]}" "${items[$i]}"
        fi
      done
      printf '\nToggle: numbers (e.g. "1 3"), "a" = all, "n" = none, Enter = accept, "q" = cancel\n> '
    } >&2
    IFS= read -r input || return 2
    case "$input" in
      q | Q) return 2 ;;
      "")
        for ((i = 0; i < n; i++)); do
          if [ "${states[$i]}" = "on" ]; then
            printf '%s\n' "${tags[$i]}"
          fi
        done
        return 0
        ;;
      a | A)
        for ((i = 0; i < n; i++)); do states[i]="on"; done
        ;;
      n | N)
        for ((i = 0; i < n; i++)); do states[i]="off"; done
        ;;
      *)
        local -a tokens=()
        read -r -a tokens <<<"$input"
        for idx in "${tokens[@]}"; do
          if [[ "$idx" =~ ^[0-9]+$ ]] && [ "$idx" -ge 1 ] && [ "$idx" -le "$n" ]; then
            i=$((idx - 1))
            if [ "${states[$i]}" = "on" ]; then states[i]="off"; else states[i]="on"; fi
          fi
        done
        ;;
    esac
  done
}

# tui_hub <title> <prompt> <tag> <label> [<tag> <label> ...]
# A settings menu whose first entry is always "done" (accepted with Enter).
tui_hub() {
  local title="$1"
  local prompt="$2"
  shift 2
  tui_menu "$title" "$prompt" "done" "Continue with these settings" "$@"
}

# tui_menu <title> <prompt> <tag> <item> [<tag> <item> ...]
# Echoes the selected tag. Returns 0 on OK, 2 on cancel.
tui_menu() {
  local title="$1"
  local prompt="$2"
  shift 2
  if [ "$TUI_ENGINE" = "whiptail" ]; then
    local -a args=()
    local count=0
    while [ "$#" -ge 2 ]; do
      args+=("$1" "$2")
      shift 2
      count=$((count + 1))
    done
    [ "$count" -gt 0 ] || return 2
    local wrapped_prompt prompt_lines avail list_height height
    wrapped_prompt=$(tui_wrap_text "$prompt")
    prompt_lines=$(tui_line_count "$wrapped_prompt")
    avail=$((TUI_HEIGHT - prompt_lines - 8))
    if [ "$avail" -lt 2 ]; then
      avail=2
    fi
    list_height="$count"
    if [ "$list_height" -gt "$avail" ]; then
      list_height="$avail"
    fi
    if [ "$list_height" -gt 14 ]; then
      list_height=14
    fi
    height=$((list_height + prompt_lines + 8))
    if [ "$height" -gt "$TUI_HEIGHT" ]; then
      height="$TUI_HEIGHT"
    fi
    local result=""
    if result=$(whiptail --backtitle "$TUI_BACKTITLE" --title "$title" --menu "${wrapped_prompt}"$'\n' "$height" "$TUI_WIDTH" "$list_height" "${args[@]}" 3>&1 1>&2 2>&3); then
      printf '%s\n' "$result"
      return 0
    fi
    return 2
  fi
  local -a tags=()
  local -a items=()
  while [ "$#" -ge 2 ]; do
    tags+=("$1")
    items+=("$2")
    shift 2
  done
  local n="${#tags[@]}"
  [ "$n" -gt 0 ] || return 2
  local choice="" i
  while true; do
    {
      printf '\n=== %s ===\n%s\n\n' "$title" "$prompt"
      for ((i = 0; i < n; i++)); do
        printf '  %2d) %-14s %s\n' "$((i + 1))" "${tags[$i]}" "${items[$i]}"
      done
      printf '\nSelect [1-%d] or tag ("q" = cancel): ' "$n"
    } >&2
    IFS= read -r choice || return 2
    case "$choice" in
      q | Q) return 2 ;;
    esac
    if [[ "$choice" =~ ^[0-9]+$ ]] && [ "$choice" -ge 1 ] && [ "$choice" -le "$n" ]; then
      printf '%s\n' "${tags[$((choice - 1))]}"
      return 0
    fi
    for ((i = 0; i < n; i++)); do
      if [ "$choice" = "${tags[$i]}" ]; then
        printf '%s\n' "$choice"
        return 0
      fi
    done
    printf 'Invalid selection.\n' >&2
  done
}
