import type { Role } from '../types';

export interface AdminUser {
  id: string;
  email: string;
  display_name: string;
  role: Role;
  disabled: boolean;
  deleted_at: number | null;
  created_at: number;
  last_seen: number | null;
  messages_count: number;
}

export interface AdminUsersResponse {
  items: AdminUser[];
  total: number;
}

export interface AdminSession {
  id: string;
  user_id?: string | null;
  user_email?: string | null;
  email?: string | null;
  ua: string | null;
  ip: string | null;
  created_at: number;
  expires_at: number;
}

export interface AdminSessionsResponse {
  items: AdminSession[];
}

export interface AdminInvite {
  code: string;
  created_at: number;
  expires_at: number | null;
  used_by: string | null;
  used_at: number | null;
}

export interface AdminInvitesResponse {
  items: AdminInvite[];
}

export interface AdminStats {
  uptime_sec: number;
  ws_connections: number;
  users_online: number;
  messages_total: number;
  messages_24h: number;
  users_total: number;
  users_24h: number;
  conversations_total: number;
  blobs_total: number;
  db_size_bytes: number;
  media_bytes: number;
  thumbs_bytes: number;
  avatars_bytes: number;
  uploads_bytes: number;
  storage_bytes: number;
  disk_total_bytes: number;
  disk_free_bytes: number;
  rss_bytes: number;
  cpu_percent: number;
  mem_total_bytes: number;
  mem_used_bytes: number;
}

export type AuditResult = 'ok' | 'denied' | 'failed';

export interface AdminAuditEntry {
  id: string;
  at: number;
  actor_id: string | null;
  actor_email?: string | null;
  action: string;
  result: AuditResult;
  target: string | null;
  ip: string | null;
}

export interface AdminAuditResponse {
  items: AdminAuditEntry[];
  has_more: boolean;
}

export interface ResetToken {
  token: string;
  expires_at: number;
}

export interface AdminBlobAttachment {
  id: string;
  name: string;
  conversation_id: string | null;
  message_id: string | null;
}

export interface AdminBlob {
  sha256: string;
  size: number;
  mime: string;
  created_at: number;
  last_access_at: number | null;
  expires_at: number | null;
  attachments: AdminBlobAttachment[];
}

export interface AdminBlobsResponse {
  items: AdminBlob[];
  has_more: boolean;
}

export interface AdminUpload {
  id: string;
  user_id: string;
  user_email: string;
  name: string;
  mime: string;
  size: number;
  received: number;
  created_at: number;
}

export interface AdminUploadsResponse {
  items: AdminUpload[];
}

/** Один сэмпл истории нагрузки (`GET /api/v1/admin/metrics`). */
export interface AdminMetricSample {
  ts: number;
  cpu_percent: number;
  mem_used_bytes: number;
  mem_total_bytes: number;
  disk_free_bytes: number;
  disk_total_bytes: number;
  rss_bytes: number;
}

export interface AdminMetricsResponse {
  step_sec: number;
  items: AdminMetricSample[];
}
