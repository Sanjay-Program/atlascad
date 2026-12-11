# Enterprise Identity, Authentication & Role-Based Access Control (RBAC)

AtlasCAD has a **local** identity layer: Argon2id password accounts, random bearer sessions, and opt-in enforcement. It is not an enterprise IdP. SSO (SAML, Okta, Entra, Google Workspace) is **not implemented** and a request naming a provider is refused with `501`; there is no password reset by email, no MFA, and no hosted multi-tenant deployment.

## Verified status (2026-12-10)

| Capability | Status | Evidence |
|---|---|---|
| Password storage | **Verified** | Argon2id PHC hashes in `<project>.users.json`, written atomically; the plaintext is never stored or returned. Unit tests cover hashing, wrong password, duplicate address, weak password, privileged self-service role, corrupt file and round-trip |
| Sign-in | **Verified** | `POST /api/auth/login` with `email` + `password` returns `credential_verified: true` and a 256-bit random token; a wrong password is `401` and writes an `authentication` audit row |
| Session enforcement | **Verified (opt-in)** | `cad-studio --require-auth`: every `/api/*` call except `/api/health`, `/api/deploy/status`, `/api/auth/login` and `/api/auth/register` needs `Authorization: Bearer <token>`; a demo identity switch is refused |
| Role enforcement | **Verified (opt-in)** | A `Viewer` session gets `403` on `POST`/`PUT`/`PATCH`/`DELETE`; a `Design Engineer` session succeeds. Integration test asserts both |
| SSO / IdP | **Absent** | refused with `501`; no adapter exists |
| MFA / password reset | **Absent** | not implemented |
| Multi-tenant hosting | **Absent** | one local studio per process; team data is a UI model |

The rest of this document describes the intended enterprise design and the demo role model. Where it says "production-ready" or "SSO support", read it as a design target, not a shipped capability; the table above is the shipped state.

---

## 1. Authentication Architecture

AtlasCAD's identity layer connects local-first workstation ergonomics with commercial SaaS security governance.

```mermaid
flowchart TD
    User["Engineering User / Collaborator"] --> AuthUI["Auth Dialog & Topbar User Pill"]
    AuthUI -->|Bearer Session Token / Cookies| APIRouter["cad-studio REST Gateway"]
    
    subgraph AuthCore ["AtlasCAD Identity & RBAC Core"]
        SessionMgr["Session Manager (720h TTL, SHA-256 Tokens)"]
        RBAC["Role-Based Access Control Engine (RBAC)"]
        OrgContext["Multi-Tenant Organization & Team Context"]
        KeyStore["Personal Access Token (PAT) Key Store"]
        AuditLog["ISO 9001 / AS9100 Merkle Audit Logger"]
    end
    
    APIRouter --> AuthCore
    AuthCore -->|Permissions Verified| Subsystems["CAD Kernel · Asset Store · HPC Jobs · 3D Reviews"]
```

### Key Capabilities:
- **Zero-Friction Role Switching**: 1-click test identities enable instant testing of different permission levels across `Chief Architect`, `Lead Engineer`, `Design Engineer`, and `Reviewer` roles.
- **Multi-Tenant Team Workspaces**: Seamless switching between operational teams (`team_aero_structures`, `team_propulsion`, `team_robotics`, `team_compliance`, `personal_sandbox`).
- **Personal Access Tokens (PAT)**: Headless developer API keys for Python SDK automation, automated CI/CD batch testing, and CAD container pipelines.
- **SSO (design target, not shipped)**: the contracts for SAML 2.0, Microsoft Entra ID, Okta and Google Workspace are described here, but no adapter exists and every SSO sign-in is refused with `501`.
- **Integrated Audit Trail**: Every identity mutation, session token issuance, and team switch is anchored into the ISO 9001 / AS9100 cryptographic audit chain.

---

## 2. Enterprise Engineering Roles & Permissions Matrix

| Permission String | Description | Chief Architect (`usr_sanjay`) | Lead Engineer (`usr_elena`) | Design Engineer (`usr_marcus`) | Airworthiness Reviewer (`usr_sara`) | Guest / Viewer |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| `cad:read` | Read & inspect 3D models and 2D drawings | ✅ | ✅ | ✅ | ✅ | ✅ |
| `cad:mutate` | Add sketches, extrude, cut, revolve, modify parameters | ✅ | ✅ | ✅ | ❌ | ❌ |
| `cad:export` | Export STEP AP214, STL, DXF, 3MF, DaVinci, Unity | ✅ | ✅ | ✅ | ✅ | ❌ |
| `assets:publish_public` | Publish components to global marketplace | ✅ | ❌ | ❌ | ❌ | ❌ |
| `assets:publish_team` | Publish components to verified team catalog | ✅ | ✅ | ✅ | ❌ | ❌ |
| `assets:publish_private`| Save confidential components in private sandbox | ✅ | ✅ | ✅ | ❌ | ❌ |
| `collab:lease_locks` | Acquire optimistic entity leases on bodies/features | ✅ | ✅ | ✅ | ❌ | ❌ |
| `collab:comment` | Anchor 3D spatial review pins & threaded replies | ✅ | ✅ | ✅ | ✅ | ✅ |
| `collab:review_resolve`| Mark design review pins as `Resolved` / Closed | ✅ | ✅ | ❌ | ❌ | ❌ |
| `admin:manage_users` | Provision and de-provision organizational seats | ✅ | ❌ | ❌ | ❌ | ❌ |
| `admin:api_keys` | Generate and revoke Personal Access Tokens (PAT) | ✅ | ✅ | ❌ | ❌ | ❌ |
| `hpc:unlimited` | Bypass HPC simulation queue limits | ✅ | ❌ | ❌ | ❌ | ❌ |

---

## 3. Commercial SaaS Licensing ($2,000 / Year Tier)

AtlasCAD includes native validation and enforcement for the **$2,000 / Year Commercial Enterprise License**, delivering 10x economic value compared to legacy CAD vendors:

- **Compliant Enterprise License Key**: Cryptographically formatted license certificate (e.g. `ATLAS-ENT-2026-X889-K992-FLIGHT`).
- **Seat Allocation & Quotas**: 10 active concurrent engineer seats per team workspace, with real-time seat tracking.
- **Unlimited Advanced Features Included**:
  - Full 6-DOF Waverider Supersonic Aerodynamics Simulator with video capture.
  - Multi-tier Content-Addressable Asset Store (Public, Team, Private).
  - Optimistic entity leases and 3D spatial design review pins.
  - AS9100 / ISO 9001 Merkle audit chain with SHA-256 compliance hashing.
  - Unlimited STEP AP214, DXF, ASTM 3MF, and DaVinci Resolve OpenUSD exports.

---

## 4. REST API Reference

### Identity & Profile
- `GET /api/auth/me`: Returns current authenticated identity, active team, license status, seat usage, and organizational directory.
- `POST /api/auth/login`: Verify `email` + `password` against the Argon2id store and return a bearer token. Without a password this is a demo identity switch, refused when `--require-auth` is on. An `sso_provider` is refused with `501`.
- `POST /api/auth/register`: Provision a new organizational seat with custom role and team assignment.
- `POST /api/auth/logout`: Invalidate session and transition to Guest Reviewer mode.
- `POST /api/auth/switch-team`: Dynamically switch the user's active engineering team workspace.

### Developer API Keys (PAT)
- `GET /api/auth/api-keys`: List active Personal Access Tokens.
- `POST /api/auth/api-keys`: Generate a new Personal Access Token with specific capability scopes (`cad:read`, `cad:mutate`, `sim:hypersonic`, `export:all`).
- `POST /api/auth/api-keys/revoke`: Immediately revoke an API key.

### Sessions & Security Audit
- `GET /api/auth/sessions`: List active concurrent sessions, IP origins, browser user-agents, and login timestamps.
