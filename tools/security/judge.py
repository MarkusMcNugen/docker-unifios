"""Holds scanners' findings against the accepted list.

judge.py REPORTS ACCEPTED SOURCE...

SOURCE names the reports in REPORTS to judge: semgrep (semgrep.json),
trivy-image (trivy-image.json), trivy-system (trivy-system.json), testssl
(every testssl-*.json, its findings from MEDIUM up) or zap (every
zap-*.json, each alert at each address it was raised at). Prints one line
per finding: accepted, with the reason, or not accepted. Exits 1 when a
finding is not accepted or a named source has no report, since a scan that
wrote nothing has not shown there is nothing.

ACCEPTED holds one accepted finding a line: the tool, the finding's id, where
it may occur and the reason, separated by tabs; lines starting with # are
comments. A semgrep id is its rule, and where is searched in the finding's
path and line. A trivy id is the vulnerability's id or the secret's rule, and
where is searched in the target, package path, package and installed version
of a vulnerability, or the target and line of a secret. A testssl id is its
finding's id, and where is ":" and the port. A ZAP id is the alert's plugin
id, and where is the method and address. An accepted line no finding
matched is reported, so the list can lose it.
"""

import glob
import json
import os
import re
import sys


def accepted_list(path):
    rows = []
    with open(path, encoding="utf-8") as lines:
        for number, line in enumerate(lines, 1):
            text = line.rstrip("\n")
            if not text.strip() or text.lstrip().startswith("#"):
                continue
            fields = [field.strip() for field in text.split("\t")]
            if len(fields) != 4 or not all(fields):
                raise SystemExit(f"{path}:{number}: expected tool, id, where and reason, separated by tabs")
            tool, ident, where, reason = fields
            rows.append({"tool": tool, "id": ident, "where": re.compile(where), "text": where,
                         "reason": reason, "used": 0})
    return rows


def read_json(path):
    with open(path, encoding="utf-8") as stream:
        return json.load(stream)


def semgrep_findings(data):
    for result in data.get("results", []):
        extra = result.get("extra", {})
        message = " ".join(extra.get("message", "").split())[:120]
        where = f"{result.get('path', '')}:{result.get('start', {}).get('line', '')}"
        yield ("semgrep", result.get("check_id", ""), extra.get("severity", ""), message, where)
    print(f"semgrep: {len(data.get('errors', []))} files or rules it could not read, as semgrep.json lists")


def trivy_findings(data):
    for result in data.get("Results") or []:
        target = result.get("Target", "")
        for vuln in result.get("Vulnerabilities") or []:
            where = " ".join(part for part in (target, vuln.get("PkgPath", ""), vuln.get("PkgName", ""),
                                               vuln.get("InstalledVersion", "")) if part)
            title = " ".join((vuln.get("Title") or "").split())[:120]
            yield ("trivy", vuln.get("VulnerabilityID", ""), vuln.get("Severity", ""), title, where)
        for secret in result.get("Secrets") or []:
            where = f"{target}:{secret.get('StartLine', '')}"
            yield ("trivy", secret.get("RuleID", ""), secret.get("Severity", ""), secret.get("Title", ""), where)


def testssl_findings(data):
    for item in data:
        if item.get("severity") in ("MEDIUM", "HIGH", "CRITICAL"):
            yield ("testssl", item.get("id", ""), item["severity"], item.get("finding", ""),
                   f":{item.get('port', '')}")


def zap_findings(data):
    for site in data.get("site", []):
        for alert in site.get("alerts", []):
            instances = alert.get("instances") or [{"uri": site.get("@name", ""), "method": ""}]
            for instance in instances:
                where = f"{instance.get('method', '')} {instance.get('uri', '')}".strip()
                yield ("zap", str(alert.get("pluginid", "")), alert.get("riskdesc", ""),
                       alert.get("alert", ""), where)


SOURCES = {
    "semgrep": ("semgrep", "semgrep.json", semgrep_findings),
    "trivy-image": ("trivy", "trivy-image.json", trivy_findings),
    "trivy-system": ("trivy", "trivy-system.json", trivy_findings),
    "testssl": ("testssl", "testssl-*.json", testssl_findings),
    "zap": ("zap", "zap-*.json", zap_findings),
}


def main():
    if len(sys.argv) < 4 or any(source not in SOURCES for source in sys.argv[3:]):
        raise SystemExit(f"usage: judge.py REPORTS ACCEPTED SOURCE... (SOURCE: {', '.join(SOURCES)})")
    reports, accepted_path, sources = sys.argv[1], sys.argv[2], sys.argv[3:]
    accepted = accepted_list(accepted_path)
    missing = []
    findings = {}
    for source in sources:
        _, pattern, reader = SOURCES[source]
        paths = sorted(glob.glob(os.path.join(reports, pattern)))
        if not paths:
            missing.append(os.path.join(reports, pattern))
        for path in paths:
            for finding in reader(read_json(path)):
                findings[finding] = findings.get(finding, 0) + 1
    refused = 0
    for (tool, ident, severity, name, where), count in findings.items():
        times = f" ({count} times)" if count > 1 else ""
        row = next((row for row in accepted
                    if row["tool"] == tool and row["id"] == ident and row["where"].search(where)), None)
        if row:
            row["used"] += count
            print(f"accepted {tool} {ident} {where}{times}: {row['reason']}")
        else:
            refused += count
            print(f"not accepted {tool} {ident} {severity} {name} at {where}{times}")
    for path in missing:
        print(f"missing report {path}")
    tools = {SOURCES[source][0] for source in sources}
    for row in accepted:
        if not row["used"] and row["tool"] in tools:
            print(f"no finding matched accepted {row['tool']} {row['id']} {row['text']}")
    total = sum(findings.values())
    print(f"{total} findings: {total - refused} accepted, {refused} not accepted; {len(missing)} reports missing")
    return 1 if refused or missing else 0


if __name__ == "__main__":
    sys.exit(main())
