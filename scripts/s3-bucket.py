#!/usr/bin/env python3
"""Create a bucket in an S3-compatible store and let the public read what may
be public: objects under ipfs/ and ipns/, by name. No listing, nothing else.

    AWS_ACCESS_KEY_ID=... AWS_SECRET_ACCESS_KEY=... \
        scripts/s3-bucket.py http://127.0.0.1:9100 <bucket>

For MinIO and other stores that take bucket policies. R2 has none: there the
rule belongs in the CDN (docs/self-hosting.md). Standard library only."""
import datetime, hashlib, hmac, json, os, sys, urllib.error, urllib.parse, urllib.request


def call(endpoint, method, path, query="", body=b""):
    key, secret = os.environ["AWS_ACCESS_KEY_ID"], os.environ["AWS_SECRET_ACCESS_KEY"]
    region = os.environ.get("AWS_REGION", "us-east-1")
    host = urllib.parse.urlsplit(endpoint).netloc
    now = datetime.datetime.now(datetime.timezone.utc)
    t, day = now.strftime("%Y%m%dT%H%M%SZ"), now.strftime("%Y%m%d")
    digest = hashlib.sha256(body).hexdigest()
    headers = {"host": host, "x-amz-content-sha256": digest, "x-amz-date": t}
    names = ";".join(sorted(headers))
    canonical = "\n".join([method, path, query, *(f"{k}:{headers[k]}" for k in sorted(headers)), "", names, digest])
    scope = f"{day}/{region}/s3/aws4_request"
    to_sign = "\n".join(["AWS4-HMAC-SHA256", t, scope, hashlib.sha256(canonical.encode()).hexdigest()])
    k = ("AWS4" + secret).encode()
    for part in (day, region, "s3", "aws4_request"):
        k = hmac.new(k, part.encode(), hashlib.sha256).digest()
    sig = hmac.new(k, to_sign.encode(), hashlib.sha256).hexdigest()
    headers["authorization"] = f"AWS4-HMAC-SHA256 Credential={key}/{scope}, SignedHeaders={names}, Signature={sig}"
    url = endpoint.rstrip("/") + path + (f"?{query}" if query else "")
    req = urllib.request.Request(url, data=body or None, method=method, headers=headers)
    return urllib.request.urlopen(req, timeout=20).read()


def main():
    endpoint, bucket = sys.argv[1], sys.argv[2]
    try:
        call(endpoint, "PUT", f"/{bucket}")
    except urllib.error.HTTPError as e:
        if b"BucketAlreadyOwnedByYou" not in e.read():
            raise
    policy = {
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow", "Principal": {"AWS": ["*"]}, "Action": ["s3:GetObject"],
            "Resource": [f"arn:aws:s3:::{bucket}/ipfs/*", f"arn:aws:s3:::{bucket}/ipns/*"],
        }],
    }
    call(endpoint, "PUT", f"/{bucket}", "policy=", json.dumps(policy).encode())


main()
