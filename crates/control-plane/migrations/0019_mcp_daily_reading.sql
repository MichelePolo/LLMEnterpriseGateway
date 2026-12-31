-- When the catalog of an MCP server is read again without anyone asking (ADR-0064). Every
-- reading moves it one day ahead; who starts one takes it by moving it first, so that more
-- replicas read a server once.
ALTER TABLE mcp_servers
    ADD COLUMN read_due_at TIMESTAMPTZ NOT NULL DEFAULT now() + interval '1 day';
