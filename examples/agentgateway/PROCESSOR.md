# External billing processor

> Historical evaluation evidence. The relay, Rig encoder and processor profiles
> described here are retired. See [current data-plane setup](../../docs/development.md#agentgateway-data-plane-conformance).

The local development route accepts POST /v1/chat/completions. Agentgateway v1.8.0 forwards one paid request to a fixed loopback supplier. The oxsum process hosts an optional loopback Envoy v3 ExternalProcessor listener. Configure the same supplier socket in both processes. A dedicated shared secret in gRPC initial metadata authenticates the configured proxy. Possession of the customer consumption key remains necessary for admission.

Each HTTP request owns one full-duplex processing stream. The processor collects up to 2 MiB of customer input before acknowledging headers. The existing authenticated oxsum chat route builds the supplier request and commits the reservation and recovery attempt. The processor checks the approved destination, replaces the customer headers and body with the admitted request and releases them to the proxy. Replay and refusal return an immediate HTTP response. Only the explicitly accepted provider-reported policy and a single supplier are supported.

The proxy sends supplier headers and raw response bytes to the processor. The ordinary oxsum whole-body and incremental SSE parsers checkpoint usage and confirm settlement. The proxy receives only the resulting oxsum headers and body. The existing financial recovery worker owns any interrupted operation. The processor bounds processing time and uses backpressure in both directions. It terminates the gRPC stream with a non-OK status even after completion so a closed processor cannot authorize additional processing.

Keep the trusted route configuration, supplier socket and credentials under operator control. Use the pinned template without additional header transforms, retries, caches, mirrors or other backends. Drain the route before changing the mapping.

## Run the same-host example

1. Install the pinned binary with `python3 scripts/agentgateway.py install`. Start the synthetic supplier with `python3 examples/agentgateway/mock-provider.py`.
2. In oxsum configure a funded customer's single OpenAI channel with base URL `http://127.0.0.1:18081`, an internal policy permitting the loopback address, a credential and the model's price. Publish and accept the provider-reported text v2 billing policy for both whole and streamed calls.
3. Set `OXSUM_PROCESSOR_ADDR=127.0.0.1:18085`, `OXSUM_PROCESSOR_SUPPLIER=127.0.0.1:18081` and a dedicated random `OXSUM_PROCESSOR_TOKEN` of at least 32 alphanumeric characters. Start oxsum normally.
4. Copy `processor.json` to a private local file. Replace `REPLACE_WITH_DEDICATED_PROCESSOR_TOKEN` with the same secret, preserving the CEL string quotes. Run the verified Agentgateway binary with `-f /path/to/private-config.json`.
5. Call `http://127.0.0.1:18080/v1/chat/completions` using the customer consumption key and published model. Use the returned `x-oxsum-request-id` to retrieve the charge receipt. The whole response also carries the settled charge header.

The processor and supplier listeners use loopback HTTP. Stop new admissions and drain open operations before changing either socket. To roll back, direct new clients to the ordinary oxsum gateway and let already admitted calls close on their original route.

The external stream exposes the confirmed terminal events and request ID. Agentgateway v1.8.0 can mutate only trailers originating at the supplier. Use the receipt for the settled stream charge.

## Call the proxy with Rig

Follow the [Rig chat example](../rig-chat/README.md) with
`OXSUM_BASE_URL=http://127.0.0.1:18080/v1`, your customer key and your published
model. Use the ordinary oxsum HTTP listener to look up charge receipts.
To include the Rig executable in the real-proxy conformance suite, pass its
path to `python3 scripts/agentgateway.py test --rig-binary /path/to/oxsum-rig-chat`
with the same explicit `DATABASE_URL` as the [relay tests](README.md).
