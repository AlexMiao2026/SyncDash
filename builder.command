#!/bin/sh
set -u

project_root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

builder_root=${BUILDER_HOME:-}
if [ -z "$builder_root" ]; then
  search_root=$project_root
  while :; do
    if [ -x "$search_root/Rust_Tauri/builder_app/engine/builder_general.command" ]; then
      builder_root=$search_root/Rust_Tauri/builder_app/engine
      break
    fi
    parent_root=$(dirname -- "$search_root")
    [ "$parent_root" != "$search_root" ] || break
    search_root=$parent_root
  done
fi

if [ -z "$builder_root" ] || [ ! -x "$builder_root/builder_general.command" ]; then
  echo "Builder General not found. Move the project under the Code root or set BUILDER_HOME."
  exit 1
fi
exec "$builder_root/builder_general.command" --project-root-hint "$project_root" syncdash "$@"
