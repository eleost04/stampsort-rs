#!/bin/sh
set -eu
cd "$(dirname "$0")"
if [ ! -e .env ]; then
    umask 077
    printf 'STAMPSORT_PASSWORD=%s\n' "$(openssl rand -hex 18)" > .env
    echo '已生成访问密码，保存在 .env 中。'
fi
docker compose up -d --build
