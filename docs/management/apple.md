---
title: "Manage Apple devices"
titleSuffix: "Mattrax Docs"
description: "Manage iPhone, iPad and Mac devices with Mattrax."
---

# Apple

TODO: APNS Setup

TODO: Renewing the APNs certificate and recording that. Warning about being same account.

TODO: Explain Supervision and lock/wipe stuff

TODO: Enrollment

TODO: Using secrets? Can secrets be injected into mobileconfig's???

TODO: Using CLI to validate what is valid or not in mobileconfig (bypass using config param)

TODO: Policy types and using `mobileconfig`'s

TODO: DEP and VPP (unsupported for now but have section for it in the future)

```
policies:
  - policies/hello_android.yaml
  - path: policies/apple/wifi.mobileconfig
    conditions:
      os: ios
      os_version: ">= 17"
  - path: policies/apple/restrictions.mobileconfig
    raw: true
  - path: policies/apple/custom.json
    kind: declaration
  - path: policies/apple/root.pem
    kind: certificate
```
