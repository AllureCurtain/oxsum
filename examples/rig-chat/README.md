# Billed chat with Rig

This Rust client uses rig-core 0.47.1 to send one Chat Completions request. Set the oxsum customer consumption key, the gateway base URL including /v1, and a model published by that business. The business manages the supplier credential in oxsum.

    export OXSUM_API_KEY='<customer consumption key>'
    export OXSUM_BASE_URL='http://127.0.0.1:3000/v1'
    export OXSUM_MODEL='chat-model'
    cargo run --locked --manifest-path examples/rig-chat/Cargo.toml -- whole 'Hello'
    cargo run --locked --manifest-path examples/rig-chat/Cargo.toml -- stream 'Hello'

Each invocation makes a separate billable request with an output ceiling of 64 tokens. The stream example collects the completed stream before printing the text and Rig’s normalized token counts as JSON. Rig can derive a component from totals. Counts unavailable to the SDK appear as null. Oxsum's charge receipt supplies the authoritative debit. Rig runs in the caller and the server owns supplier conversion and settlement.

## Run the real HTTP and database check

From a development worktree with the shared Cargo target directory configured:

    cargo build --locked --manifest-path examples/rig-chat/Cargo.toml
    export OXSUM_RIG_BIN="$(cargo metadata --format-version 1 --no-deps --manifest-path examples/rig-chat/Cargo.toml | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"]+"/debug/oxsum-rig-chat")')"
    DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo nextest run --locked -p oxsum-server --test server --run-ignored only -E 'test(=operations::rig_client_charges_whole_and_stream_once_each)'

The test starts a loopback oxsum listener and synthetic supplier, funds a test customer, runs this executable, then checks each settlement in PostgreSQL.
