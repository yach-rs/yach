---
title: "Privacy Policy"
description: "What Yach, its phone app and yach.fun collect, and where your data goes."
template: doc.html
---

# Privacy Policy

_Last updated: 9 December 2026_

Yach is open source software that runs on your own machines. This policy covers the Yach desktop app, the Yach phone app and the website at yach.fun. Yach has no accounts and no server of its own that your work passes through.

## What we collect

**Nothing.** The Yach apps contain no analytics, advertising, tracking or crash reporting. We don't receive your code, prompts, conversations, tickets, documents, files or contact details. You can check this in the [source code](https://github.com/yach-rs/yach).

## Where your data lives

Your projects, tickets, conversations and settings are stored on your own computer. Yach only works inside its own folders and the project folders you choose. It never searches the rest of your disk.

The phone app pairs directly with your computer by scanning a QR code. It shows and acts on data from your computer, and keeps only what it needs to stay connected and display it. Your identity keys are held in your device's secure storage.

## Connections Yach makes

- **Between your devices.** Paired machines connect to each other directly, encrypted end to end. When a direct connection isn't possible, traffic passes through public relay and discovery servers run by [n0](https://n0.computer), the makers of the iroh networking library. Those servers see your device's network address and its public device key, but can't read the encrypted content.
- **Coding agents you choose.** Yach runs the coding harnesses and agents you install and configure, under your own accounts with them. What those tools send to their providers is governed by those providers' terms and privacy policies, not this one.
- **Integrations you enable.** If you connect Yach to services such as Slack, Telegram or a Git host, it exchanges data with them only as you set up.

## Phone permissions

The phone app uses the **camera** only to scan the pairing QR code; the operating system decodes it and Yach never stores camera images. It uses **photos** only for images you pick to attach to a chat, and **notifications** to tell you when work needs you. Each can be denied or revoked in your phone's settings.

## The website

yach.fun is a static site hosted on [Cloudflare](https://www.cloudflare.com/privacypolicy/), which handles requests and may keep standard server logs such as IP addresses. Its fonts load from [Google Fonts](https://policies.google.com/privacy), which receives your IP address when it serves them. The site sets no cookies and runs no analytics.

Downloads are served from GitHub Releases, under [GitHub's privacy statement](https://docs.github.com/site-policy/privacy-policies/github-general-privacy-statement). Yach's apt and yum repositories redirect package downloads there as well.

## Children

Yach is a developer tool and is not directed at children under 13.

## Changes

If this policy changes, we'll update this page and the date above.

## Contact

Questions about privacy: [open an issue on GitHub](https://github.com/yach-rs/yach/issues).
