#!/usr/bin/env bash
# Installs GI DLSS as Genshin Impact's Astrolabe.dll under Wine or Proton; re-run after game updates.
set -euo pipefail
shopt -s nullglob

usage() {
    echo "usage: install.sh [--uninstall] [--game DIR] [--prefix WINEPREFIX] [--yes]"
}

# Internal checks only; everything the user should read goes through show or fail.
die() {
    printf 'install.sh: %s\n' "$*" >&2
    exit 1
}

warn() {
    printf 'warning: %s\n' "$*" >&2
}

# The approved installer wording; keep in sync with crates/installer/src/text.rs.
NOT_INSTALLED="GI DLSS is not installed yet."
INSTALLED="GI DLSS is installed."
INSTALL="Install"
REINSTALL="Reinstall"
INSTALL_NOTE="Run this again after each game update."
UNINSTALL="Uninstall"
UNINSTALL_NOTE="Restores the original game files. Your settings are kept."
CHOOSE_FOLDER="Choose another game folder..."
CANCEL="Cancel"
NOT_FOUND_HEADING="Genshin Impact wasn't found"
NOT_FOUND_BODY='Select the folder that contains GenshinImpact.exe (usually named "Genshin Impact game").'
PICKER_TITLE="Select the folder that contains GenshinImpact.exe"
WRONG_FOLDER_HEADING="That's not the game folder"
TRY_AGAIN="Press Enter to try again, or Ctrl+C to cancel."
RUNNING_HEADING="Genshin Impact is running"
RUNNING_BODY="Close the game."
INSTALL_DONE_HEADING="GI DLSS is installed"
INSTALL_DONE_BODY=("Start the game and enable DLSS in Graphics settings." "" "Run this installer again after each game update.")
UNINSTALL_DONE_HEADING="GI DLSS is uninstalled"
UNINSTALL_DONE_BODY=("The original game files are restored." "Your settings were kept.")
NO_BACKUP_BODY="The original Astrolabe.dll backup wasn't found. Repair the game files in the launcher before playing."
NO_BACKUP_INSTALL="The original Astrolabe.dll backup wasn't found. Repair the game files in the launcher, then run this installer again."
ERROR_HEADING="Something went wrong"
INCOMPLETE_PAYLOAD="Some installer files are missing. Extract the whole GI DLSS zip to a folder, then run the installer from there."
UNKNOWN_ASTROLABE="The game's Astrolabe.dll has been changed by something else. Repair the game files in the launcher, then run this installer again."
GAME_TOO_NEW="This version of Genshin Impact is newer than this GI DLSS release supports. Download the latest GI DLSS release."
FILE_ERROR="A game file couldn't be changed. Close the game and the launcher, then try again."
OWN_FILE_ERROR="A GI DLSS file couldn't be copied. Close the game, then try again."
NO_APPDATA="Your AppData folder couldn't be found."
NOT_ROOT="Run the installer as your own user, not as root."

payload=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)
uninstall=0
yes=0
game=""
prefix=""
bad=""
while (($#)); do
    case "$1" in
        --uninstall) uninstall=1 ;;
        --yes | -y) yes=1 ;;
        --game | --prefix)
            if [[ -z "${2:-}" ]]; then
                bad="$1 needs a folder"
            elif [[ "$1" == --game ]]; then
                game=$2
            else
                prefix=$2
            fi
            (($# > 1)) && shift
            ;;
        --game=*) game=${1#*=} ;;
        --prefix=*) prefix=${1#*=} ;;
        -h | --help) usage; exit 0 ;;
        -*) bad="unknown option $1" ;;
        *) if [[ -z "$game" ]]; then game=$1; else bad="unexpected argument $1"; fi ;;
    esac
    shift
done
# Like the Windows installer: --yes refuses unreadable arguments, otherwise they are ignored.
if [[ -n "$bad" ]]; then
    if ((yes)); then
        printf 'install.sh: %s\n' "$bad" >&2
        usage >&2
        exit 2
    fi
    printf 'install.sh: ignoring the arguments: %s\n' "$bad" >&2
    uninstall=0 game="" prefix=""
fi

# Same exit codes as the Windows installer: 0 done, 1 failed, 2 cancelled.
trap 'echo; exit 2' INT
# Dialogs print here, so functions whose stdout is captured can still show them.
exec 3>&1

# A heading, then each argument as a line of the body.
show() {
    printf '\n%s\n\n' "$1" >&3
    shift
    printf '%s\n' "$@" >&3
}

# The optional detail is the technical line the Windows installer only logs.
fail() {
    show "$ERROR_HEADING" "$1" 3>&2
    [[ -z "${2:-}" ]] || printf 'install.sh: %s\n' "$2" >&2
    exit 1
}

# Runs a copy, move or delete as `file_op game|own SHOWN COMMAND...`; SHOWN is the file the user sees named.
file_op() {
    local scope=$1 shown=$2 output body
    shift 2
    output=$("$@" 2>&1) && return 0
    output=${output%%$'\n'*}
    body=$FILE_ERROR
    [[ "$scope" == own ]] && body=$OWN_FILE_ERROR
    if [[ -n "$output" ]]; then
        show "$ERROR_HEADING" "$body" "" "${output##*: } (${shown##*/})" 3>&2
        printf 'install.sh: %s\n' "$output" >&2
    else
        show "$ERROR_HEADING" "$body" 3>&2
    fi
    exit 1
}

# Copies tree $2 over $3 file by file, so an error names the file that failed.
copy_tree() {
    local scope=$1 from=$2 to=$3 path target
    file_op "$scope" "$to" mkdir -p "$to"
    while IFS= read -r -d '' path; do
        target=$to/${path#"$from"/}
        if [[ -d "$path" ]]; then
            file_op "$scope" "$target" mkdir -p "$target"
        else
            file_op "$scope" "$target" cp -fT "$path" "$target"
        fi
    done < <(find "$from" -mindepth 1 -print0)
}

if ((EUID == 0)); then
    # sudo swaps $HOME for /root and leaves root-owned folders GI DLSS cannot write its log to.
    fail "$NOT_ROOT"
fi

# Without --yes, choices are read from stdin; end of input cancels.
interactive() {
    ((!yes))
}

# False when the user cancelled.
try_again() {
    local answer
    interactive || return 1
    read -r -p "$TRY_AGAIN" answer || return 1
}

data_home=${XDG_DATA_HOME:-$HOME/.local/share}
agl_roots=(
    "${LAUNCHER_FOLDER:-$data_home/anime-game-launcher}"
    "$HOME/.var/app/moe.launcher.an-anime-game-launcher/data/anime-game-launcher"
)
search_roots=(
    "${agl_roots[@]}"
    "$data_home/Steam/steamapps/compatdata"
    "$HOME/.steam/steam/steamapps/compatdata"
    "$HOME/.var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps/compatdata"
    "$data_home/bottles/bottles"
    "$HOME/.var/app/com.usebottles.bottles/data/bottles/bottles"
    "$HOME/Games"
    "$HOME/.wine"
)
driver_wine_dirs=(/usr/lib/nvidia/wine /usr/lib64/nvidia/wine /usr/lib/x86_64-linux-gnu/nvidia/wine)

has_display() {
    [[ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]]
}

# Prints the chosen folder, or nothing when the user cancels or --yes forbids asking.
# The optional $2 goes after the title only in the typed prompt, where an empty answer stands for Cancel.
ask_dir() {
    local title=$1 answer=""
    interactive || return 0
    if has_display && command -v zenity >/dev/null; then
        zenity --file-selection --directory --title="$title" 2>/dev/null || true
    elif has_display && command -v kdialog >/dev/null; then
        kdialog --getexistingdirectory "$HOME" --title "$title" 2>/dev/null || true
    else
        read -r -p "$title${2:+, $2}: " answer || true
        printf '%s' "${answer/#\~/$HOME}"
    fi
}

# Symlinks resolved, so ~/.steam/steam and ~/.local/share/Steam compare equal.
real_dir() {
    (cd "$1" && pwd -P)
}

# GenshinImpact or YuanShen when $1 holds the game's exe and its Plugins folder.
game_name() {
    local name
    for name in GenshinImpact YuanShen; do
        if [[ -f "$1/$name.exe" && -d "$1/${name}_Data/Plugins" ]]; then
            printf '%s' "$name"
            return 0
        fi
    done
    return 1
}

# Unsigned little-endian integer of $2 bytes at offset $3 of file $1.
read_uint() {
    od -An -v -t "u$2" -j "$3" -N "$2" "$1" | tr -d ' \n'
}

c_string() {
    dd if="$1" bs=1 skip="$2" count=256 2>/dev/null | tr '\0' '\n' | sed -n 1p
}

pe_sections=()
pe_section_count=0
pe_export_offset=""

rva_to_offset() {
    local i va size raw
    for ((i = 0; i < pe_section_count; i++)); do
        va=${pe_sections[i * 10 + 3]} size=${pe_sections[i * 10 + 4]} raw=${pe_sections[i * 10 + 5]}
        if (($1 >= va && $1 < va + size)); then
            printf '%s' $(($1 - va + raw))
            return 0
        fi
    done
    return 1
}

# Reads the section table and export directory offset of PE32+ $1 into the pe_* globals.
pe_load() {
    local file=$1 nt table directory
    nt=$(read_uint "$file" 4 60)
    [[ $(read_uint "$file" 2 $((nt + 24))) == 523 ]] || die "$file is not a 64-bit DLL"
    pe_section_count=$(read_uint "$file" 2 $((nt + 6)))
    table=$((nt + 24 + $(read_uint "$file" 2 $((nt + 20)))))
    read -r -a pe_sections <<<"$(od -An -v -t u4 -j "$table" -N $((40 * pe_section_count)) "$file" | tr -s ' \n' '  ')"
    pe_export_offset=""
    directory=$(read_uint "$file" 4 $((nt + 24 + 112)))
    ((directory)) || return 0
    pe_export_offset=$(rva_to_offset "$directory") || die "$file: broken export directory"
}

# The name a PE32+ DLL was linked as.
pe_module() {
    local offset
    pe_load "$1"
    [[ -n "$pe_export_offset" ]] || return 0
    offset=$(rva_to_offset "$(read_uint "$1" 4 $((pe_export_offset + 12)))") || die "$1: broken export module name"
    c_string "$1" "$offset"
}

# Export names of a PE32+ DLL, one per line.
pe_exports() {
    local file=$1 count names rva offset
    pe_load "$file"
    [[ -n "$pe_export_offset" ]] || return 0
    count=$(read_uint "$file" 4 $((pe_export_offset + 24)))
    ((count)) || return 0
    names=$(rva_to_offset "$(read_uint "$file" 4 $((pe_export_offset + 32)))") || die "$file: broken export names"
    for rva in $(od -An -v -t u4 -j "$names" -N $((4 * count)) "$file"); do
        offset=$(rva_to_offset "$rva") || die "$file: broken export name"
        c_string "$file" "$offset"
    done
}

# gi_dlss.dll, or gi_dlss_loader.dll with Astrolabe exports: earlier builds used the loader as the proxy.
is_ours() {
    local module
    [[ -f "$1" ]] || return 1
    module=$(pe_module "$1" 2>/dev/null | tr '[:upper:]' '[:lower:]')
    [[ "$module" == gi_dlss.dll ]] && return 0
    [[ "$module" == gi_dlss_loader.dll ]] && pe_exports "$1" 2>/dev/null | grep -x Astrolabe_Init >/dev/null
}

# The certificate table names the game's publisher; no signature check, only a guard against other mods.
signed_by_publisher() {
    local nt offset size
    nt=$(read_uint "$1" 4 60)
    offset=$(read_uint "$1" 4 $((nt + 24 + 144)))
    size=$(read_uint "$1" 4 $((nt + 24 + 148)))
    ((offset && size)) || return 1
    dd if="$1" bs=1 skip="$offset" count="$size" 2>/dev/null | grep -aE 'COGNOSPHERE|miHoYo' >/dev/null
}

# Read from the overlay and log lines baked into the DLL; empty when they change.
payload_version() {
    [[ -f "$payload/Astrolabe.dll" ]] || return 0
    LC_ALL=C grep -m1 -aoE '(gi-dlss|GI DLSS) [0-9]+\.[0-9]+\.[0-9]+[^ ]* (debug|loaded)' "$payload/Astrolabe.dll" |
        sed -nE '1s/.* ([^ ]+) [a-z]+$/\1/p' || true
}

# Prints `path` lines (game, then prefix) from an Anime Game Launcher config.json.
agl_paths() {
    local config=$1
    [[ -f "$config" ]] || return 0
    if command -v jq >/dev/null; then
        jq -r '.game.path.global // empty, .game.path.china // empty, "prefix=" + (.game.wine.prefix // "")' "$config" 2>/dev/null || true
        return 0
    fi
    grep -oE '"(global|china)"[[:space:]]*:[[:space:]]*"[^"]*"' "$config" | sed 's/.*"\([^"]*\)"$/\1/' || true
    sed -n '/"prefix"[[:space:]]*:/{s/.*"prefix"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/prefix=\1/p;q;}' "$config"
}

find_games() {
    local root line
    for root in "${agl_roots[@]}"; do
        while IFS= read -r line; do
            [[ "$line" == prefix=* ]] || printf '%s\n' "$line"
        done < <(agl_paths "$root/config.json")
        printf '%s\n' "$root/Genshin Impact" "$root/YuanShen"
    done
    for root in "${search_roots[@]}" "${WINEPREFIX:-}"; do
        [[ -n "$root" && -d "$root" ]] || continue
        # Heroic's <prefix>/pfx/drive_c/Program Files/HoYoPlay/... Plugins sits 12 deep.
        find "$root" -maxdepth 13 -type d \( -path '*/GenshinImpact_Data/Plugins' -o -path '*/YuanShen_Data/Plugins' \) \
            -printf '%h\n' 2>/dev/null || true
    done
}

# Asks until the user picks a game folder; prints nothing when they give up.
browse_game() {
    local dir
    while :; do
        dir=$(ask_dir "$PICKER_TITLE")
        [[ -n "$dir" ]] || return 0
        if [[ -d "$dir" ]] && game_name "$dir" >/dev/null; then
            printf '%s' "$dir"
            return 0
        fi
        wrong_folder "$dir" || return 0
    done
}

# False when the user cancelled instead of trying again.
wrong_folder() {
    show "$WRONG_FOLDER_HEADING" "$1 doesn't contain GenshinImpact.exe. Choose the folder named \"Genshin Impact game\"."
    try_again
}

# Interactive runs take the first folder found, as on Windows; only --yes refuses to guess.
pick_game() {
    local candidate dir seen
    local -a found=()
    while IFS= read -r candidate; do
        dir=${candidate%/GenshinImpact_Data}
        dir=${dir%/YuanShen_Data}
        game_name "$dir" >/dev/null || continue
        dir=$(real_dir "$dir")
        for seen in "${found[@]}"; do
            [[ "$seen" == "$dir" ]] && continue 2
        done
        found+=("$dir")
    done < <(find_games)
    if ((${#found[@]} == 1)) || { ((${#found[@]} > 1)) && interactive; }; then
        printf '%s' "${found[0]}"
        return 0
    fi
    if ((${#found[@]} > 1)); then
        printf 'Found several game folders:\n' >&3
        printf '  %s\n' "${found[@]}" >&3
    else
        show "$NOT_FOUND_HEADING" "$NOT_FOUND_BODY"
    fi
    if ! interactive; then
        echo "Run this again with --game <folder>." >&3
        exit 1
    fi
    browse_game
}

# The prefix an Anime Game Launcher runs $1 in: the game sits in its folder or its config.json names it.
agl_prefix() {
    local root line wine match
    for root in "${agl_roots[@]}"; do
        [[ -d "$root" ]] || continue
        wine="" match=0
        [[ "$1" == "$(real_dir "$root")"/* ]] && match=1
        while IFS= read -r line; do
            if [[ "$line" == prefix=* ]]; then
                wine=${line#prefix=}
            elif [[ -d "$line" && "$(real_dir "$line")" == "$1" ]]; then
                match=1
            fi
        done < <(agl_paths "$root/config.json")
        ((match)) || continue
        [[ -z "$wine" && -d "$root/prefix/drive_c" ]] && wine=$root/prefix
        printf '%s' "$wine"
        return 0
    done
}

pick_prefix() {
    local derived=""
    if [[ "$game" == */drive_c/* ]]; then
        derived=${game%%/drive_c/*}
    else
        derived=$(agl_prefix "$game")
    fi
    [[ -z "$derived" ]] && derived=${WINEPREFIX:-}
    [[ -z "$derived" ]] && derived=$(ask_dir "Wine prefix the game runs in (the folder holding drive_c)" "empty if none")
    printf '%s' "$derived"
}

# Proton prefixes run as steamuser; plain Wine uses the Unix user's name.
prefix_user() {
    local users="$1/drive_c/users" dir
    local -a others=()
    if [[ -d "$users/steamuser" ]]; then
        printf 'steamuser'
        return 0
    fi
    if [[ -n "${USER:-}" && -d "$users/$USER" ]]; then
        printf '%s' "$USER"
        return 0
    fi
    for dir in "$users"/*/; do
        dir=${dir%/}
        dir=${dir##*/}
        [[ "$dir" == Public ]] || others+=("$dir")
    done
    ((${#others[@]} == 1)) && printf '%s' "${others[0]}"
    return 0
}

game_running() {
    if ! command -v pgrep >/dev/null; then
        warn "pgrep not found, cannot check that the game is closed"
        return 1
    fi
    pgrep -f 'GenshinImpact\.exe|YuanShen\.exe' >/dev/null
}

is_builtin() {
    grep -qaE 'Wine (builtin|placeholder) DLL' "$1"
}

# Plain Wine lacks what Proton sets up itself; copies NGX from the driver and names the rest.
check_wine_prefix() {
    local system32="$prefix/drive_c/windows/system32" name dir source
    if [[ ! -d "$system32" ]]; then
        warn "$system32 not found; start the game once in this prefix, then run this again"
        return 0
    fi
    for name in nvngx.dll _nvngx.dll; do
        source=""
        for dir in "${driver_wine_dirs[@]}"; do
            if [[ -f "$dir/$name" ]]; then
                source=$dir/$name
                break
            fi
        done
        if [[ -z "$source" ]]; then
            [[ -f "$system32/$name" ]] || warn "no $name in the prefix or the NVIDIA driver's Wine folder; DLSS needs it"
        elif ! cmp -s "$source" "$system32/$name"; then
            # Must match the host driver, so a driver update needs a re-run (Proton does this every launch).
            file_op own "$system32/$name" cp -fT "$source" "$system32/$name"
            echo "Copied $name from the NVIDIA driver into the prefix. Run this again after driver updates."
        fi
    done
    if [[ ! -f "$system32/d3d11.dll" ]] || is_builtin "$system32/d3d11.dll"; then
        warn "DXVK is not installed in this prefix; DLSS needs it"
    fi
    if [[ ! -f "$system32/nvapi64.dll" ]] || is_builtin "$system32/nvapi64.dll"; then
        warn "dxvk-nvapi (nvapi64.dll) is not installed in this prefix; DLSS needs it"
    fi
    if [[ ! -f "$system32/d3d12.dll" ]] || is_builtin "$system32/d3d12.dll"; then
        warn "vkd3d-proton (d3d12.dll) is not installed in this prefix; frame generation needs it"
    fi
}

print_launch_notes() {
    echo
    if [[ "$user" != steamuser ]]; then
        echo "Wine: start the game with DXVK_ENABLE_NVAPI=1 WINEDLLOVERRIDES=\"nvapi,nvapi64=n\""
    fi
    if [[ "$user" == steamuser || -z "$user" ]]; then
        echo "Proton: use Proton 9 or newer. Proton 8 and older: launch with PROTON_ENABLE_NVAPI=1 %command%"
    fi
}

# Clears what older installs left in <game>/gi-dlss; a dev symlink there is left alone.
tidy_old_folder() {
    local old="$game/gi-dlss" name
    [[ -L "$old" || ! -d "$old" ]] && return 0
    for name in ngx streamline licenses gi_dlss.dll gi_dlss.pdb gi_dlss_loader.dll versions.toml trace_focus.txt; do
        file_op game "$old/$name" rm -rf "${old:?}/$name"
    done
    rmdir "$old" 2>/dev/null || true
}

# Sets the game globals for folder $1, which game_name has accepted.
use_game() {
    game=$(real_dir "$1")
    exe=$(game_name "$game")
    plugins="$game/${exe}_Data/Plugins"
    proxy="$plugins/Astrolabe.dll"
}

menu=0
interactive && ((!uninstall)) && menu=1

if [[ -n "$game" ]] && ! { [[ -d "$game" ]] && game_name "$game" >/dev/null; }; then
    wrong_folder "$game" || exit "$((yes ? 1 : 2))"
    game=$(browse_game) || exit
elif [[ -z "$game" ]]; then
    game=$(pick_game) || exit
fi
[[ -n "$game" ]] || exit 2
use_game "$game"

version=$(payload_version)
heading="GI DLSS${version:+ $version}"
action=install
((uninstall)) && action=uninstall
while :; do
    state=$NOT_INSTALLED
    is_ours "$proxy" && state=$INSTALLED
    show "$heading" "Game folder:" "$game" "" "$state"
    ((menu)) || break
    choices=(install)
    printf '\n  1) %s\n     %s\n' "$([[ "$state" == "$INSTALLED" ]] && echo "$REINSTALL" || echo "$INSTALL")" "$INSTALL_NOTE"
    if [[ "$state" == "$INSTALLED" ]]; then
        choices+=(uninstall)
        printf '  2) %s\n     %s\n' "$UNINSTALL" "$UNINSTALL_NOTE"
    fi
    choices+=(change cancel)
    printf '  %s) %s\n' "$((${#choices[@]} - 1))" "$CHOOSE_FOLDER" "${#choices[@]}" "$CANCEL"
    answer=""
    until [[ "$answer" =~ ^[1-9]$ ]] && ((answer <= ${#choices[@]})); do
        read -r -p "[1-${#choices[@]}]: " answer || exit 2
    done
    case "${choices[answer - 1]}" in
        install | uninstall) action=${choices[answer - 1]}; break ;;
        change)
            # Ctrl+C here is the dialog's Cancel: back to the menu, as on Windows.
            trap 'echo >&3' INT
            picked=$(browse_game) || picked=""
            trap 'echo; exit 2' INT
            [[ -n "$picked" ]] && use_game "$picked"
            ;;
        cancel) exit 2 ;;
    esac
done

while game_running; do
    show "$RUNNING_HEADING" "$RUNNING_BODY"
    try_again || exit "$((yes ? 1 : 2))"
done

[[ -n "$prefix" ]] || prefix=$(pick_prefix)
user=""
if [[ -n "$prefix" ]]; then
    [[ -d "$prefix/drive_c" ]] || fail "$prefix is not a Wine prefix (it has no drive_c folder)."
    prefix=$(real_dir "$prefix")
    user=$(prefix_user "$prefix")
    [[ -n "$user" ]] || fail "$NO_APPDATA" "cannot tell the user folder in $prefix/drive_c/users; start the game once, then run this again"
    appdata="$prefix/drive_c/users/$user/AppData"
    data="$appdata/Local/Genshin Impact/gidlss"
    settings="$appdata/Roaming/Genshin Impact/gidlss"
else
    # gi_dlss.dll falls back to <game>/gi-dlss when the prefix's AppData copy is missing.
    warn "no Wine prefix; the NVIDIA files go to $game/gi-dlss"
    data="$game/gi-dlss"
    settings=""
fi

# Same order gi_dlss.dll looks for the original in.
originals=("$proxy.orig" "$game/AstrolabeOrig.dll" "$game/Astrolabe.dll.orig")
current=""
for candidate in "${originals[@]}"; do
    if [[ -f "$candidate" ]]; then
        current=$candidate
        break
    fi
done

if [[ "$action" == uninstall ]]; then
    backup_missing=0
    # A missing proxy means an install died between moving the original and copying ours.
    if [[ ! -f "$proxy" ]] || is_ours "$proxy"; then
        if [[ -n "$current" ]]; then
            file_op game "$proxy" mv -f "$current" "$proxy"
        else
            # The launcher's repair brings the game's own DLL back.
            file_op game "$proxy" rm -f "$proxy"
            backup_missing=1
        fi
    fi
    file_op game "$proxy.new" rm -f "$proxy.new"
    if [[ -n "$prefix" ]]; then
        for name in ngx streamline licenses; do
            file_op own "$data/$name" rm -rf "${data:?}/$name"
        done
    else
        warn "no Wine prefix; if GI DLSS was installed into one, run this again with --prefix"
    fi
    tidy_old_folder
    if ((backup_missing)); then
        show "$UNINSTALL_DONE_HEADING" "$NO_BACKUP_BODY"
        exit 1
    fi
    show "$UNINSTALL_DONE_HEADING" "${UNINSTALL_DONE_BODY[@]}"
    exit 0
fi

dll="$payload/Astrolabe.dll"
[[ -f "$dll" ]] || fail "$INCOMPLETE_PAYLOAD" "no Astrolabe.dll next to install.sh"
is_ours "$dll" || fail "$INCOMPLETE_PAYLOAD" "$dll is not a GI DLSS build"
for name in ngx streamline licenses; do
    [[ -d "$payload/$name" ]] || fail "$INCOMPLETE_PAYLOAD" "no $name folder next to install.sh"
done

# Every check runs before the first copy, so a refused install leaves the game as it was.
fresh=0
if [[ -f "$proxy" ]] && ! is_ours "$proxy"; then
    # A fresh install, or a game update put a new original back over the proxy.
    if [[ -n "$current" ]] && ! signed_by_publisher "$proxy"; then
        fail "$UNKNOWN_ASTROLABE" "$proxy is neither GI DLSS nor the game's signed original, and $current exists"
    fi
    fresh=1
    original=$proxy
elif [[ -n "$current" ]]; then
    original=$current
else
    fail "$NO_BACKUP_INSTALL" "no original Astrolabe.dll next to the proxy or the exe"
fi
wanted=$(pe_exports "$original" 2>/dev/null | sort -u) || fail "$UNKNOWN_ASTROLABE" "$original is not a readable DLL"
grep -qx Astrolabe_Init <<<"$wanted" || fail "$UNKNOWN_ASTROLABE" "$original does not look like Astrolabe.dll"
missing=$(comm -23 <(printf '%s\n' "$wanted") <(pe_exports "$dll" | sort -u) | tr '\n' ' ')
[[ -z "$missing" ]] || fail "$GAME_TOO_NEW" "this GI DLSS build lacks Astrolabe exports the game has: ${missing% }"

# Copied over what is there, so files the user added to ngx/ or streamline/ survive.
for name in ngx streamline licenses; do
    copy_tree own "$payload/$name" "$data/$name"
done
[[ -z "$settings" ]] || file_op own "$settings" mkdir -p "$settings"

# Staged, and the original moved back if the swap fails, so the game always keeps an Astrolabe.dll.
trap 'rm -f "$proxy.new"; ((!fresh)) || [[ -f "$proxy" ]] || mv -f "${originals[0]}" "$proxy"' EXIT
file_op game "$proxy" cp -fT "$dll" "$proxy.new"
if ((fresh)); then
    # Kept in Plugins: the original looks for crashreport.exe beside itself.
    file_op game "$proxy" mv -fT "$proxy" "${originals[0]}"
fi
file_op game "$proxy" mv -fT "$proxy.new" "$proxy"
trap - EXIT
# Only after the swap: a legacy loader proxy needs the old gi_dlss.dll until then.
[[ "$data" != "$game/gi-dlss" ]] && tidy_old_folder

if [[ -n "$prefix" && "$user" != steamuser ]]; then
    check_wine_prefix
fi
show "$INSTALL_DONE_HEADING" "${INSTALL_DONE_BODY[@]}"
print_launch_notes
