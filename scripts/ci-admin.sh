#!/usr/bin/env bash
# Build the admin and wp-server, install an empty database, and run the
# Playwright journey in admin/e2e. Exits non-zero on any failure.
#
# MariaDB: when WP_TEST_DATABASE_URL is unset, start mariadb:11.4 in Docker
# and remove it on exit. When the URL is set, do not start a server container.
# Create wp_rust_admin_e2e when the login can, and drop it afterwards. If it
# cannot, install with a throwaway table prefix on the named database and drop
# only those tables. See reference/spec/QUESTIONS.md (issue 31).
set -euo pipefail

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"
export DOCKER_CLI_HINTS=false
export PLAYWRIGHT_HTML_OPEN=never

SERVER_PID=""
DB_CONTAINER=""
SQL_CONTAINER=""
LOG=""
SQL_HOST=""
SQL_PORT=""
SQL_USER=""
SQL_PASSWORD=""
SQL_DATABASE=""
WP_TABLE_PREFIX="wp_"
CLEANUP_DATABASE=""
CLEANUP_PREFIX=""
HTTP_PORT=""

cleanup() {
    local status=$?
    if [ -n "$SERVER_PID" ]; then
        kill "$SERVER_PID" >/dev/null 2>&1 || true
        local n=0
        while [ "$n" -lt 5 ] && kill -0 "$SERVER_PID" >/dev/null 2>&1; do
            n=$((n + 1))
            sleep 1
        done
        kill -9 "$SERVER_PID" >/dev/null 2>&1 || true
        wait "$SERVER_PID" >/dev/null 2>&1 || true
    fi
    if [ -n "$CLEANUP_DATABASE" ] || [ -n "$CLEANUP_PREFIX" ]; then
        if ! cleanup_database; then
            echo "database cleanup failed" >&2
            if [ "$status" -eq 0 ]; then
                status=1
            fi
        fi
    fi
    if [ -n "$SQL_CONTAINER" ]; then
        docker rm -f "$SQL_CONTAINER" >/dev/null 2>&1 || true
    fi
    if [ -n "$DB_CONTAINER" ]; then
        docker rm -f "$DB_CONTAINER" >/dev/null 2>&1 || true
    fi
    if [ "$status" -ne 0 ] && [ -n "$LOG" ] && [ -f "$LOG" ]; then
        echo "----- wp-server log -----" >&2
        cat "$LOG" >&2 || true
    fi
    if [ -n "$LOG" ]; then
        rm -f "$LOG"
    fi
    exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

start_docker_database() {
    if ! command -v docker >/dev/null 2>&1; then
        echo "docker is required when WP_TEST_DATABASE_URL is unset" >&2
        exit 1
    fi
    DB_CONTAINER="wp-rust-admin-e2e-$$"
    docker rm -f "$DB_CONTAINER" >/dev/null 2>&1 || true
    echo "Starting MariaDB 11.4..."
    docker run -d --name "$DB_CONTAINER" \
        -p 127.0.0.1::3306 \
        -e MARIADB_DATABASE=wordpress \
        -e MARIADB_USER=wp \
        -e MARIADB_PASSWORD=wp \
        -e MARIADB_ROOT_PASSWORD=root \
        -e TZ=UTC \
        mariadb:11.4 \
        --character-set-server=utf8mb4 \
        --collation-server=utf8mb4_unicode_ci >/dev/null

    local ready=0
    local i=0
    while [ "$i" -lt 60 ]; do
        if docker exec "$DB_CONTAINER" healthcheck.sh --connect --innodb_initialized >/dev/null 2>&1; then
            ready=1
            break
        fi
        i=$((i + 1))
        sleep 2
    done
    if [ "$ready" -ne 1 ]; then
        echo "MariaDB did not become ready" >&2
        docker logs "$DB_CONTAINER" >&2 || true
        exit 1
    fi
    local ports
    ports=$(docker port "$DB_CONTAINER" 3306/tcp || true)
    ports=${ports%%$'\n'*}
    SQL_PORT=${ports##*:}
    SQL_PORT=${SQL_PORT//$'\r'/}
    if [ -z "$SQL_PORT" ]; then
        echo "could not read the published MariaDB port" >&2
        exit 1
    fi
    SQL_HOST=127.0.0.1
    SQL_USER=wp
    SQL_PASSWORD=wp
    SQL_DATABASE=wordpress
    WP_TABLE_PREFIX=wp_
    echo "MariaDB is ready on ${SQL_HOST}:${SQL_PORT}."
}

parse_database_url() {
    local parser
    parser=$(mktemp)
    cat >"$parser" <<'EOF'
const raw = process.argv[2];
let url;
try {
  url = new URL(raw);
} catch (err) {
  console.error("WP_TEST_DATABASE_URL is not a URL");
  process.exit(1);
}
if (url.protocol !== "mysql:") {
  console.error("WP_TEST_DATABASE_URL must start with mysql://");
  process.exit(1);
}
const database = decodeURIComponent(url.pathname.replace(/^\//, "").replace(/\/$/, ""));
const user = decodeURIComponent(url.username);
const password = decodeURIComponent(url.password);
const host = url.hostname;
const port = url.port || "3306";
if (!database || !user || !host) {
  console.error("WP_TEST_DATABASE_URL needs a user, host, and database name");
  process.exit(1);
}
if (!/^[A-Za-z0-9_]+$/.test(database)) {
  console.error("The database name in WP_TEST_DATABASE_URL must match [A-Za-z0-9_]+");
  process.exit(1);
}
if (!/^[0-9]+$/.test(port)) {
  console.error("The port in WP_TEST_DATABASE_URL must be numeric");
  process.exit(1);
}
if (host.includes(":")) {
  console.error("WP_TEST_DATABASE_URL host must be a hostname or IPv4 address");
  process.exit(1);
}
const quote = (value) => "'" + String(value).replace(/'/g, "'\\''") + "'";
process.stdout.write(
  [
    `SQL_USER=${quote(user)}`,
    `SQL_PASSWORD=${quote(password)}`,
    `SQL_HOST=${quote(host)}`,
    `SQL_PORT=${quote(port)}`,
    `SQL_DATABASE=${quote(database)}`,
  ].join("\n") + "\n",
);
EOF
    eval "$(node "$parser" "$WP_TEST_DATABASE_URL")"
    rm -f "$parser"
}

prepare_external_database() {
    if ! run_sql "$SQL_DATABASE" "SELECT 1" >/dev/null; then
        echo "could not connect to ${SQL_HOST}:${SQL_PORT}/${SQL_DATABASE}" >&2
        exit 1
    fi
    local created=wp_rust_admin_e2e
    local create_status=0
    # A login that cannot create databases is expected. The prefix fallback below handles it.
    run_sql "" "CREATE DATABASE IF NOT EXISTS \`${created}\` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci" >/dev/null 2>&1 || create_status=$?
    local use_status=0
    if [ "$create_status" -eq 0 ]; then
        run_sql "$created" "SELECT 1" >/dev/null || use_status=$?
    fi
    if [ "$create_status" -eq 0 ] && [ "$use_status" -eq 0 ]; then
        drop_prefixed_tables "$created" ""
        SQL_DATABASE=$created
        CLEANUP_DATABASE=$created
        WP_TABLE_PREFIX=wp_
        echo "Using empty database ${created} on ${SQL_HOST}:${SQL_PORT}."
        return 0
    fi
    local count
    count=$(run_sql "$SQL_DATABASE" "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = '${SQL_DATABASE}'")
    count=${count//$'\r'/}
    count=${count//[[:space:]]/}
    if [ "$count" = "0" ]; then
        CLEANUP_PREFIX=wp_
        WP_TABLE_PREFIX=wp_
        echo "Database ${SQL_DATABASE} has no tables. Tables this run creates are dropped on exit."
        return 0
    fi
    WP_TABLE_PREFIX="e2e${$}_"
    CLEANUP_PREFIX=$WP_TABLE_PREFIX
    drop_prefixed_tables "$SQL_DATABASE" "$WP_TABLE_PREFIX"
    echo "Using table prefix ${WP_TABLE_PREFIX} on ${SQL_DATABASE}. Existing tables stay in place."
}

cleanup_database() {
    local ok=0
    if [ -n "$CLEANUP_PREFIX" ]; then
        drop_prefixed_tables "$SQL_DATABASE" "$CLEANUP_PREFIX" || ok=1
    fi
    if [ -n "$CLEANUP_DATABASE" ]; then
        run_sql "" "DROP DATABASE IF EXISTS \`${CLEANUP_DATABASE}\`" || ok=1
    fi
    return "$ok"
}

# Drop tables in a database. An empty prefix drops every safe table name.
# A prefix drops only names that start with it.
drop_prefixed_tables() {
    local database="$1"
    local prefix="$2"
    local tables table
    tables=$(run_sql "$database" "SELECT table_name FROM information_schema.tables WHERE table_schema = '${database}'") || return 1
    local names=""
    for table in $tables; do
        table=${table//$'\r'/}
        if [ -z "$table" ]; then
            continue
        fi
        case "$table" in
            *[!A-Za-z0-9_]*)
                echo "refusing to drop unexpected table name: ${table}" >&2
                return 1
                ;;
        esac
        case "$table" in
            "${prefix}"*)
                names="${names}\`${table}\`,"
                ;;
        esac
    done
    names=${names%,}
    if [ -n "$names" ]; then
        run_sql "$database" "DROP TABLE ${names}" || return 1
    fi
    return 0
}

run_sql() {
    local database="$1"
    local statement="$2"
    local status=0
    if [ -n "$DB_CONTAINER" ]; then
        if [ -n "$database" ]; then
            docker exec -e MYSQL_PWD="$SQL_PASSWORD" "$DB_CONTAINER" \
                mariadb --skip-ssl -u"$SQL_USER" --protocol=tcp --batch --skip-column-names --silent \
                "$database" -e "$statement" || status=$?
        else
            docker exec -e MYSQL_PWD="$SQL_PASSWORD" "$DB_CONTAINER" \
                mariadb --skip-ssl -u"$SQL_USER" --protocol=tcp --batch --skip-column-names --silent \
                -e "$statement" || status=$?
        fi
        return "$status"
    fi
    if command -v mariadb >/dev/null 2>&1; then
        sql_local mariadb "$database" "$statement"
        return $?
    fi
    if command -v mysql >/dev/null 2>&1; then
        sql_local mysql "$database" "$statement"
        return $?
    fi
    # A published port bound to 127.0.0.1 is reachable from another container
    # via the host network on Linux. Docker Desktop (macOS) reaches it through
    # host.docker.internal instead.
    local client_host="$SQL_HOST"
    local network_args=""
    case "$SQL_HOST" in
        127.0.0.1|localhost|::1)
            if [ "$(uname -s)" = "Linux" ]; then
                client_host=127.0.0.1
                network_args="--network host"
            else
                client_host=host.docker.internal
                network_args="--add-host=host.docker.internal:host-gateway"
            fi
            ;;
    esac
    SQL_CONTAINER="wp-rust-admin-e2e-sql-$$"
    docker rm -f "$SQL_CONTAINER" >/dev/null 2>&1 || true
    # shellcheck disable=SC2086
    if [ -n "$database" ]; then
        docker run --rm --name "$SQL_CONTAINER" \
            -e MYSQL_PWD="$SQL_PASSWORD" \
            $network_args \
            mariadb:11.4 \
            mariadb --skip-ssl -h "$client_host" -P "$SQL_PORT" -u "$SQL_USER" --protocol=tcp \
            --batch --skip-column-names --silent \
            "$database" -e "$statement" || status=$?
    else
        docker run --rm --name "$SQL_CONTAINER" \
            -e MYSQL_PWD="$SQL_PASSWORD" \
            $network_args \
            mariadb:11.4 \
            mariadb --skip-ssl -h "$client_host" -P "$SQL_PORT" -u "$SQL_USER" --protocol=tcp \
            --batch --skip-column-names --silent \
            -e "$statement" || status=$?
    fi
    SQL_CONTAINER=""
    return "$status"
}

sql_local() {
    local bin="$1"
    local database="$2"
    local statement="$3"
    local status=0
    if [ -n "$database" ]; then
        MYSQL_PWD="$SQL_PASSWORD" "$bin" --skip-ssl \
            -h "$SQL_HOST" -P "$SQL_PORT" -u "$SQL_USER" --protocol=tcp \
            --batch --skip-column-names --silent \
            "$database" -e "$statement" || status=$?
    else
        MYSQL_PWD="$SQL_PASSWORD" "$bin" --skip-ssl \
            -h "$SQL_HOST" -P "$SQL_PORT" -u "$SQL_USER" --protocol=tcp \
            --batch --skip-column-names --silent \
            -e "$statement" || status=$?
    fi
    return "$status"
}

if ! command -v node >/dev/null 2>&1; then
    echo "Node.js 24 or newer is required" >&2
    exit 1
fi
node_major=$(node -p "process.versions.node.split('.')[0]")
if [ "$node_major" -lt 24 ]; then
    echo "Node.js 24 or newer is required (found $(node -v))" >&2
    exit 1
fi

if [ -z "${WP_TEST_DATABASE_URL:-}" ]; then
    start_docker_database
else
    parse_database_url
    if ! command -v mariadb >/dev/null 2>&1 && ! command -v mysql >/dev/null 2>&1; then
        if ! command -v docker >/dev/null 2>&1; then
            echo "WP_TEST_DATABASE_URL is set, and neither mysql, mariadb, nor docker is available to prepare the database" >&2
            exit 1
        fi
    fi
    prepare_external_database
fi

echo "Building the admin..."
(
    cd "$ROOT/admin"
    npm ci
    npm run build
    npx playwright install chromium
)

echo "Building wp-server..."
cargo build -p wp-server --locked

HTTP_PORT=$(node -e 'const net=require("net"); const s=net.createServer(); s.listen(0,"127.0.0.1",()=>{ console.log(s.address().port); s.close(); });')
if [ -z "$HTTP_PORT" ]; then
    echo "could not choose a port for wp-server" >&2
    exit 1
fi

LOG=$(mktemp)
echo "Starting wp-server on 127.0.0.1:${HTTP_PORT}..."
(
    cd "$ROOT"
    export DB_NAME="$SQL_DATABASE"
    export DB_USER="$SQL_USER"
    export DB_PASSWORD="$SQL_PASSWORD"
    export DB_HOST="${SQL_HOST}:${SQL_PORT}"
    export DB_CHARSET=utf8mb4
    export WP_TABLE_PREFIX
    export WP_LISTEN="127.0.0.1:${HTTP_PORT}"
    export WP_ADMIN_DIR="$ROOT/admin/dist"
    export RUST_LOG=info
    unset WP_NO_DB
    exec "$ROOT/target/debug/wp-server"
) >"$LOG" 2>&1 &
SERVER_PID=$!

ready=0
i=0
while [ "$i" -lt 90 ]; do
    if grep -q "Setup token:" "$LOG" && grep -q "listening" "$LOG"; then
        ready=1
        break
    fi
    if ! kill -0 "$SERVER_PID" >/dev/null 2>&1; then
        echo "wp-server exited before it logged a setup token" >&2
        exit 1
    fi
    i=$((i + 1))
    sleep 1
done
if [ "$ready" -ne 1 ]; then
    echo "wp-server did not log a setup token" >&2
    exit 1
fi

line=$(grep "Setup token:" "$LOG" || true)
line=${line%%$'\n'*}
token=$(printf '%s' "$line" | sed 's/.*Setup token:[[:space:]]*//; s/[[:space:]]*$//')
if [ -z "$token" ]; then
    echo "could not read the setup token from the wp-server log" >&2
    exit 1
fi

echo "Running the admin end-to-end test..."
(
    cd "$ROOT/admin"
    WP_E2E_BASE="http://127.0.0.1:${HTTP_PORT}" \
        WP_E2E_SETUP_TOKEN="$token" \
        npm run e2e
)

echo "Admin end-to-end test passed."
