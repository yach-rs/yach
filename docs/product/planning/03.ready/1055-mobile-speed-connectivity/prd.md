---
depends_on: []
roadmap_row: null
description: Improve mobile machine-to-machine speed and connectivity.
references: []
title: 1055 Mobile Speed and Connectivity
---

## To be done

* Investigate and improve mobile machine-to-machine speed and connectivity; the current connection can get quite slow.
* Identify the causes and measure improvements against the current experience.

## Researched best practices

To maximize peer-to-peer connectivity and connection speed in Iroh, keep endpoints long-lived, deploy geographically distributed private relays, and pass direct address hints during peer discovery. Iroh automatically races relay and direct UDP hole-punched paths in parallel to minimize time-to-first-byte while seamlessly upgrading to the fastest route. [1] (https://www.reddit.com/r/rust/comments/1i3u2ld/a_tour_of_iroh/?googsrc=ai-uk), [2] (https://github.com/n0-computer/iroh/blob/main/iroh/docs/relays.md?googsrc=ai-uk), [3] (https://docs.iroh.computer/what-is-iroh?googsrc=ai-uk), [4] (https://branch8.com/posts/iroh-1-0-distributed-systems-protocol-apac-infrastructure?googsrc=ai-uk)

1. Optimize Time-to-Connect & Discovery

• Reuse a single Endpoint across sessions. Creating an endpoint triggers QAD (QUIC Address Discovery) probes to all configured relays to measure latency and select a home relay. Keep a single endpoint running for your application's lifecycle rather than spinning up new endpoints per connection. [1] (https://kerkour.com/iroh-v1-p2p?googsrc=ai-uk), [2] (https://docs.iroh.computer/what-is-iroh?googsrc=ai-uk)
• Include relay and direct IP hints in NodeAddr. Dialing solely with a NodeId forces Iroh to query discovery services (such as DNS or the Mainline DHT) before initiating a handshake. Passing known relay URLs and direct socket addresses upfront eliminates lookup round-trips. [1] (https://docs.iroh.computer/about/faq?googsrc=ai-uk), [2] (https://news.ycombinator.com/item?id=44379173&googsrc=ai-uk), [3] (https://github.com/n0-computer/iroh/blob/main/iroh/docs/relays.md?googsrc=ai-uk)
• Start streaming data immediately. Iroh sends initial packets over the home relay while simultaneously attempting UDP hole punching. You do not need to wait for a direct path before sending application payloads; QUIC migrates the stream to the direct UDP path in the background once hole punching succeeds. [1] (https://www.reddit.com/r/rust/comments/1i3u2ld/a_tour_of_iroh/?googsrc=ai-uk), [2] (https://kerkour.com/iroh-v1-p2p?googsrc=ai-uk)
• Enable local network discovery for LAN peers. For devices on the same Wi-Fi or local subnet, enabling local discovery (mDNS/local swarm discovery) bypasses external relays and WAN round-trips completely. [1] (https://www.reddit.com/r/rust/comments/1hxlen4/iroh_peer2peer_but_it_works/?googsrc=ai-uk)

2. Maximize Direct Hole-Punching Success

• Ensure outbound UDP is unblocked. While Iroh falls back to HTTPS/WebSockets over TCP 443 when restricted, direct peer-to-peer hole punching requires outbound UDP traffic to traverse NAT gateways.
• Enable IPv6 where available. Iroh probes IPv4, IPv6, and LAN paths concurrently. Dual-stack environments significantly increase direct connection rates by avoiding carrier-grade NAT (CGNAT) on IPv4.
• Avoid symmetrical-to-symmetrical NAT topologies. Direct UDP hole punching succeeds in roughly 90% of network conditions, but fails when both peers sit behind strict symmetric NATs. For server-like nodes or frequent peers in strict enterprise networks, configure static port forwarding or place at least one peer behind an endpoint-independent (cone) NAT. [1] (https://github.com/n0-computer/iroh/discussions/3670?googsrc=ai-uk), [2] (https://tismtek.com/articles/iroh-peer-to-peer-networking-explained.html?googsrc=ai-uk), [3] (https://docs.iroh.computer/about/faq?googsrc=ai-uk), [4] (https://kerkour.com/iroh-v1-p2p?googsrc=ai-uk), [5] (https://branch8.com/posts/iroh-1-0-distributed-systems-protocol-apac-infrastructure?googsrc=ai-uk)

3. Tune Relay Infrastructure for Production

• Deploy self-hosted relays near your users. The default public relays provided by n0 are rate-limited and hosted in a handful of global regions. Hosting private iroh-relay instances in your target regions reduces initial handshake latency and removes public bandwidth caps. [1] (https://micrologics.org/blog/demystifying-iroh-10-how-to-build-serverless-peer-to-peer-apps-without-the-ipfs-overhead?googsrc=ai-uk), [2] (https://docs.iroh.computer/what-is-iroh?googsrc=ai-uk), [3] (https://docs.iroh.computer/about/faq?googsrc=ai-uk)
• Configure regional RelayMap tiers. Because endpoints benchmark all relays in their RelayMap on startup, provide a curated list of nearby relays rather than dozens of distant ones to keep startup probing fast. [1] (https://www.reddit.com/r/rust/comments/1i3u2ld/a_tour_of_iroh/?googsrc=ai-uk), [2] (https://docs.iroh.computer/what-is-iroh?googsrc=ai-uk)

4. Optimize QUIC & Application Protocol Throughput

• Multiplex streams over one connection. Avoid opening multiple Iroh connections to the same peer. Use QUIC's native bidirectional and unidirectional streams over a single Connection to eliminate handshake overhead and prevent head-of-line blocking.
• Use unreliable datagrams for real-time state. For latency-sensitive telemetry, gaming, or media frames where retransmission causes lag, send QUIC datagrams rather than reliable streams. [1] (https://archive.fosdem.org/2026/events/attachments/T9ACNE-iroh_p2p_connections/slides/267568/iroh_2p2_bineq6t.pdf?googsrc=ai-uk), [2] (https://www.heise.de/en/news/Iroh-1-0-turns-the-internet-into-a-secure-localhost-11337046.html?googsrc=ai-uk)
If you share a bit more about your setup, I can tailor configuration snippets or architecture advice:
• Target environment (mobile/cellular, browser Wasm, desktop, or data centre servers)
• Primary workload (large file transfers, low-latency messaging, or real-time streaming)
• Discovery mechanism you are currently using (DNS, tickets, Mainline DHT, or custom signalling)
