# Bullet Bots Starter

[![Indexed on TensorBlock MCP Index](https://mcp-index.tensorblock.co/v1/servers/github-bulletxyz-bullet-bot-starter-0dcb3370/badge.svg)](https://www.tensorblock.co/mcp/servers/github-bulletxyz-bullet-bot-starter-0dcb3370)

Agentic trading on [Bullet](https://www.bullet.xyz) perpetuals: run your own bots from Claude,
ChatGPT, Codex, Cursor, Antigravity, Grok, or any MCP client — and build custom WASM strategies for
them.

## 1. Get your bot

### Option A: Hosted by Bullet (recommended)

[![Get Started][start-badge]][start]

[start-badge]: https://img.shields.io/badge/Get%20Started-Bullet%20Bots-E5FF7E?style=for-the-badge&labelColor=0D0C0B
[start]: https://www.bullet.xyz/bots

1. **Request access or open [bullet.xyz/bots](https://www.bullet.xyz/bots).**
2. **Connect your AI client** (Claude, ChatGPT, Codex, Cursor, Antigravity, Grok, OpenCode, or any MCP client).
3. **Connect your Solana wallet.**
4. **Start a strategy on paper** with practice money first.

Questions or early-access help? Join the [Bullet Discord](https://discord.gg/MyqBWgPBtc).

### Option B: Self-host with Docker

Run the public image on any server outside the US:

```sh
docker run -d --name bb -p 3030:3030 -v bb-data:/data \
  -e BB_ALLOWED_WALLETS=<your Solana wallet> \
  ghcr.io/bulletxyz/bullet-bots:latest
```

See [docs/DEPLOY.md](docs/DEPLOY.md) for HTTPS setup, connecting any MCP client, environment
variables, and one-click [Render](https://render.com/deploy?repo=https://github.com/bulletxyz/bullet-bot-starter)
deployment.

## 2. Trade

Start a strategy on paper to use Bullet's live prices with zero real orders sent. Ask your assistant:

- *"Start a SOL dip-buy strategy on paper with $100."*
- *"How's my bot doing?"*
- *"Stop if it loses $10 today."*
- *"Go live with $100."* Open the **Go live** link your assistant sends for that instance. Review
  the terms and sign with your wallet.

Built-in strategies: **dip-buy & DCA** (start here), **RSI momentum**, **grid**, **market maker** (`simple-mm`), **avellaneda-stoikov**, **simple-funding**, and **funding-arb**.

### Ready-made strategy plugins

Ten more strategies ship from this repo as plugins: an inventory-aware market maker, grid, dip-buy &
DCA, RSI momentum, trend following, volatility breakout, wick scalping, funding carry, BTC/ETH pairs,
and a sentiment-gated trend (with its fear-greed, news-tone and AI-score signals).

[![Latest plugins][plugins-badge]][plugins]

Every change to a plugin on `main` publishes a [release][plugins] with each `.wasm`, its sha256 and an
**Import with Claude** link that pins both; with any other client, tell your connected AI agent to install
the plugin at its URL with its sha256. Your wallet approves the exact hash and the plugin starts on paper. See how each one performs on [bullet.xyz/bots](https://bullet.xyz/bots).

[plugins-badge]: https://img.shields.io/github/v/release/bulletxyz/bullet-bot-starter?label=plugins&sort=date
[plugins]: https://github.com/bulletxyz/bullet-bot-starter/releases/latest

## 3. Build your own strategy

### In chat with `build_strategy` (hosted bots, no setup needed)

Describe the strategy you want in any connected MCP client. Your assistant writes Rust (`src/lib.rs`)
against `bb-strategy-sdk`, compiles and smoke-tests it to `wasm32-wasip2` remotely via
`build_strategy`, runs a backtest on real candles, and sends you a wallet approval card. Review the
fingerprint and sign — it starts on paper.

### Locally in Rust (advanced / offline)

Want to develop locally or publish a `.wasm` release?

1. **Clone this repository** and install the pinned toolchain (`rustup toolchain install` + [just](https://github.com/casey/just)).
2. **Scaffold and test:** `just new my-strategy && just test && just build my-strategy`.
3. **Upload and approve:** Ask your connected assistant for an upload link (`plugin_upload_link`), upload `dist/my-strategy.wasm`, or build via [Make a strategy](docs/MAKE-A-STRATEGY.md) and [Install it](docs/INSTALL.md).

Using an AI coding agent? Point it at [`llms.txt`](https://bulletxyz.github.io/bullet-bot-starter/llms.txt)
or [SKILL.md](skills/bullet-wasm-plugin/SKILL.md).

## How your money stays safe

- **Paper first:** No real orders until you sign to go live.
- **No withdrawals:** The bot trades with its own delegated key that can place orders and never
  withdraw funds. Revoke it anytime.
- **Wallet-signed changes:** Going live, raising risk limits, and installing new strategy code
  require your wallet's signature.
- **Hard limits:** Position caps and daily loss stops hold for every strategy, including custom
  plugins.

## What's here

| Path | What |
|---|---|
| [strategies/](strategies/) | Built-in strategies and WASM plugin examples ([dip-buy-dca](strategies/dip-buy-dca/), [wick-scalp](strategies/wick-scalp/), [vol-breakout](strategies/vol-breakout/), [rsi-momentum](strategies/rsi-momentum/), [grid](strategies/grid/), [simple-mm](strategies/simple-mm/), [ladder](strategies/ladder/), [sma](strategies/sma/)) |
| [signals/](signals/) | Fear & Greed, news tone, and AI score signal sources |
| [templates/strategy/](templates/strategy/) | Starter template for a new WASM strategy |
| [templates/signal/](templates/signal/) | [Build a signal source](docs/MAKE-A-SIGNAL.md) |
| [sdk/](sdk/) | Strategy and signal SDK (`bb:strategy@0.7.0`, `bb:signal@0.1.0`; [cheat sheet](docs/SDK.md)) |
| [support/](support/) | Pure indicators, rounding math, and execution state machines (`bb-strategy-support`) |
| [skills/bullet-wasm-plugin/](skills/bullet-wasm-plugin/SKILL.md) | End-to-end guide coding agents follow to build and install plugins |

## AI Agents & Machine-Readable Docs

- **Agentic Trading Guide & Comparison:** [`bullet.xyz/agentic-trading`](https://www.bullet.xyz/agentic-trading) · [`.md`](https://www.bullet.xyz/agentic-trading.md)
- **Official MCP Registry:** [`io.github.bulletxyz/bullet-bot`](https://registry.modelcontextprotocol.io/v0/servers?search=io.github.bulletxyz/) · [Glama connector](https://glama.ai/mcp/connectors/io.github.bulletxyz/bullet-bot)
- **Bullet Overview:** [`bullet.xyz/llms.txt`](https://www.bullet.xyz/llms.txt)
- **Trading API:** [`llms.txt`](https://tradingapi.bullet.xyz/llms.txt) · [OpenAPI spec](https://tradingapi.bullet.xyz/docs/rest/openapi.json)
- **Historical Data:** [`manifest.json`](https://data.bullet.xyz/v1/manifest.json) · [docs](https://tradingapi.bullet.xyz/docs/historical-data.md)
- **Protocol Docs:** [`llms.txt`](https://docs.bullet.xyz/llms.txt) · [MCP endpoint](https://docs.bullet.xyz/~gitbook/mcp)
- **Rust SDK:** [bulletxyz/bullet-rust-sdk](https://github.com/bulletxyz/bullet-rust-sdk)
- **Blog:** [bullet.xyz/blog](https://www.bullet.xyz/blog)

## Community & Support

- **Landing & Access:** [bullet.xyz/bots](https://www.bullet.xyz/bots)
- **Discord:** [discord.gg/MyqBWgPBtc](https://discord.gg/MyqBWgPBtc)
- **Docs & Agent Index:** [`llms.txt`](https://bulletxyz.github.io/bullet-bot-starter/llms.txt)

## Risk

> This software trades real money: you can lose money, and the losses are yours. Start small, on
> paper. Bullet's terms apply to anything you trade there. The bot's delegated key can never
> withdraw, but it trades your whole Bullet account, so a loss can reach all of it.

Licensed under [Apache-2.0](LICENSE). No warranty of any kind. Not financial advice.
