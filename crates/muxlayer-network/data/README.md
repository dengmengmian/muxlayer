# Embedded smart-routing datasets

These files are compiled into MuxLayer Network Center and only used when the
user enables smart splitting or imports a Clash rule that references
`GEOIP,CN` / `GEOSITE,cn` / `GEOIP,PRIVATE`.

## `cn_domains.txt`

- Source: <https://github.com/v2fly/domain-list-community> `data/cn`
  (recursively resolved includes, fetched 2026-12-21).
- License: MIT (Copyright (c) 2018-2019 V2Ray). The upstream license text is
  reproduced below.
- Format: `suffix:<domain>`, `full:<domain>`, `keyword:<text>`.
  `full:` entries are loaded as suffixes because the gateway rule set only
  matches suffixes (slightly broader than exact matching, documented here).

## `cn_cidrs.txt`

- Source: APNIC delegated-extended registry data
  <https://ftp.apnic.net/stats/apnic/delegated-apnic-latest> (fetched
  2026-12-21), rows `apnic|CN|ipv4|...|allocated|assigned` converted to CIDR
  prefixes. Public registry data.
- Format: one IPv4/IPv6 CIDR per line.

## Private CIDRs

Hard-coded in `src/builtin.rs` (RFC 1918, loopback, link-local, CGNAT,
multicast, IPv6 ULA/link-local).

## v2fly/domain-list-community MIT license

```
MIT License

Copyright (c) 2018-2019 V2Ray

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```