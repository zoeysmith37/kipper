#!/bin/sh
# Dev loop once installed: rebuild, copy the binary over the installed one and relaunch.
set -e
cd "$(dirname "$0")/.."
TV=${TV_SSH:?set TV_SSH to a command that runs its argument on the TV, e.g. "ssh root@tv"}
./tools/build.sh >/dev/null
ID=$(sed -n 's/.*"id": "\(.*\)".*/\1/p' pkg/appinfo.json)
APP=/media/developer/apps/usr/palm/applications/$ID
$TV "sleep 1 | luna-send -n 1 luna://com.webos.service.applicationmanager/closeByAppId '{\"id\":\"$ID\"}' >/dev/null 2>&1; true"
$TV "cat > $APP/kipper.new && chmod +x $APP/kipper.new && mv $APP/kipper.new $APP/kipper" < build/app/kipper
$TV "sleep 1 | luna-send -n 1 luna://com.webos.service.applicationmanager/launch '{\"id\":\"$ID\"}'"
echo pushed
