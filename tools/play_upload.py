#!/usr/bin/env python3
"""
Upload a signed .aab to a Google Play track via the Android Publisher API.

Auth uses a Google Play service-account JSON key (account-wide; the same key
works for every app in the developer account). Grant it "Release to testing
tracks" in Play Console → Users and permissions.

Usage:
  play_upload.py --key <sa.json> --package com.iokig.pakyard \
                 --aab src-tauri/gen/android/app/build/outputs/bundle/universalRelease/app-universal-release.aab --track internal \
                 [--notes "Initial internal build."] [--status completed]

Exit codes: 0 success, non-zero on any failure (printed to stderr).
"""
import argparse, sys, warnings
warnings.filterwarnings("ignore")

from google.oauth2 import service_account
from googleapiclient.discovery import build
from googleapiclient.http import MediaFileUpload
from googleapiclient.errors import HttpError

SCOPES = ["https://www.googleapis.com/auth/androidpublisher"]


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--key", required=True)
    p.add_argument("--package", required=True)
    p.add_argument("--aab", required=True)
    p.add_argument("--track", default="internal")
    p.add_argument("--notes", default=None)
    p.add_argument("--status", default="completed",
                   choices=["completed", "draft", "halted", "inProgress"])
    a = p.parse_args()

    creds = service_account.Credentials.from_service_account_file(a.key, scopes=SCOPES)
    svc = build("androidpublisher", "v3", credentials=creds, cache_discovery=False)

    try:
        edit = svc.edits().insert(packageName=a.package, body={}).execute()
        eid = edit["id"]
        print(f"[play] opened edit {eid}")

        media = MediaFileUpload(a.aab, mimetype="application/octet-stream", resumable=True)
        bundle = svc.edits().bundles().upload(
            packageName=a.package, editId=eid, media_body=media).execute()
        vc = bundle["versionCode"]
        print(f"[play] uploaded AAB, versionCode={vc}")

        release = {"status": a.status, "versionCodes": [str(vc)]}
        if a.notes:
            release["releaseNotes"] = [{"language": "en-US", "text": a.notes}]
        svc.edits().tracks().update(
            packageName=a.package, editId=eid, track=a.track,
            body={"track": a.track, "releases": [release]}).execute()
        print(f"[play] assigned versionCode {vc} to track '{a.track}' (status={a.status})")

        svc.edits().commit(packageName=a.package, editId=eid).execute()
        print(f"[play] committed. Build is live on the '{a.track}' track shortly.")
    except HttpError as e:
        print(f"[play] HTTP {e.resp.status}: {str(e)[:600]}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
