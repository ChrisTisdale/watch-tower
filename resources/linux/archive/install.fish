#!/usr/bin/env fish
# Installs Watch Tower like install.sh, with the same options, and shows how to
# add it to fish's PATH.

sh (status dirname)/install.sh $argv
or exit

argparse --ignore-unknown 'prefix=' uninstall h/help -- $argv
if set -q _flag_uninstall; or set -q _flag_help
    exit
end

set -l bin ~/.local/bin
if set -q _flag_prefix
    set bin $_flag_prefix/bin
    string match -q '/*' -- $bin
    or set bin $PWD/$bin
end

if not contains -- $bin $PATH
    echo "In fish, you can add it with: fish_add_path "(string escape -- $bin)
end
