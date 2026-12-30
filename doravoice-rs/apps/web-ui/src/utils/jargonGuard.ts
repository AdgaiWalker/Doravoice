// Maps backend or network errors into plain Chinese messages with zero engineering jargon.

export function friendlyError(raw: unknown, status?: number, localReady = true): string {
  if (status === 401 || status === 403) {
    return '连接已过期，正在重新连接';
  }
  const msg = raw instanceof Error ? raw.message : String(raw ?? '');
  const lower = msg.toLowerCase();

  if (lower.includes('network') || lower.includes('failed to fetch') || lower.includes('offline')) {
    return '当前离线，录音将保存在本机';
  }
  if (lower.includes('timeout') || lower.includes('timed out')) {
    return localReady
      ? '云端响应较慢，已自动切换本地离线识别'
      : '云端响应较慢，且本地模型未就绪';
  }
  if (lower.includes('unauthorized') || lower.includes('auth')) {
    return '连接已过期，正在重新连接';
  }
  if (lower.includes('permission') || lower.includes('microphone') || lower.includes('notallowed')) {
    return '需要开启麦克风权限才能录音';
  }
  if (
    lower.includes('arrearage') ||
    lower.includes('good standing') ||
    lower.includes('access denied') ||
    lower.includes('insufficient')
  ) {
    return localReady
      ? '当前云端模型未纳入当前券包或额度不足，已自动切至本地千问实时识别'
      : '当前云端模型未纳入当前券包或额度不足，且本地模型未就绪（原声仍会自动保留）';
  }
  if (lower.includes('invalidapikey') || lower.includes('invalid_api_key')) {
    return '阿里云百炼密钥无效，请重新检查并保存';
  }
  if (lower.includes('missing_dashscope') || lower.includes('api key')) {
    return '请先填写阿里云百炼访问密钥';
  }
  if (lower.includes('custom_ws_url_requires_explicit_api_key')) {
    return '自定义服务地址需要同时填写对应密钥';
  }
  return '操作未完成，请稍后重试';
}

export function formatFriendlyDuration(ms: number): string {
  const totalSec = Math.max(0, Math.round(ms / 1000));
  const hours = Math.floor(totalSec / 3600);
  const mins = Math.floor((totalSec % 3600) / 60);
  const secs = totalSec % 60;
  if (hours > 0) return `${hours}小时${mins}分`;
  if (mins > 0) return `${mins}分${secs.toString().padStart(2, '0')}秒`;
  return `${secs}秒`;
}

export function formatFriendlyClock(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  return d.toLocaleTimeString('zh-CN', { hour12: false, hour: '2-digit', minute: '2-digit' });
}

export function formatFriendlyDayGroup(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '更早';
  const now = new Date();
  const todayKey = `${now.getFullYear()}-${now.getMonth()}-${now.getDate()}`;
  const y = new Date(now);
  y.setDate(now.getDate() - 1);
  const yesterdayKey = `${y.getFullYear()}-${y.getMonth()}-${y.getDate()}`;
  const key = `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`;
  if (key === todayKey) return '今天';
  if (key === yesterdayKey) return '昨天';
  return `${d.getMonth() + 1}月${d.getDate()}日`;
}
