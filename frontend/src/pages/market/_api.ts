import { get, post } from '../../lib/api';
import i18n from '../../i18n/i18n';
import type { DeployJob, DeployRun } from '../deploy/_api';

/**
 * 应用市场。
 *
 * 装出来的东西**就是部署任务**（同一批记录、同一个日志通道），所以这里不重造一套
 * 执行相关的类型，直接从部署页借 `DeployJob` / `DeployRun` / `readRunLog` —— 两处
 * 各写一份必然漂移。
 */

export type AppPort = {
  /** 回传用户填值时的键。 */
  key: string;
  label: string;
  label_en: string;
  /** 容器内端口，只读 —— 改了容器里的服务根本不会去听。 */
  container: number;
  host_default: number;
  hint: string;
  hint_en: string;
};

export type AppEnv = {
  key: string;
  label: string;
  label_en: string;
  default: string;
  /** 密码类：用密码框。 */
  secret: boolean;
  required: boolean;
  /** 最短长度，0 表示不限。MinIO 少于 8 位容器会直接退出。 */
  min_len: number;
  hint: string;
  hint_en: string;
};

export type AppVolume = {
  host: string;
  container: string;
  label: string;
  label_en: string;
};

export type InstalledApp = {
  job_id: string;
  name: string;
  dir: string;
  /** draft | running | success | failed */
  status: string;
  network: string;
  ports: Record<string, number>;
  container_id: string | null;
  last_run_at: string | null;
  last_exit_code: number | null;
  /** 上一次部署没成功 —— 目录在、容器不在，界面要说成「安装失败」而不是「已安装」。 */
  failed: boolean;
};

export type MarketApp = {
  id: string;
  name: string;
  tagline: string;
  tagline_en: string;
  /** database | cache | storage */
  category: string;
  image: string;
  version: string;
  homepage: string;
  docs: string;
  license: string;
  default_name: string;
  ports: AppPort[];
  env: AppEnv[];
  volumes: AppVolume[];
  notes: string[];
  notes_en: string[];
  /** 装过就有，没装过是 null。 */
  installed: InstalledApp | null;
};

export type InstallOptions = {
  app: string;
  name?: string;
  network?: string;
  ports?: Record<string, number>;
  env?: Record<string, string>;
};

/**
 * 预检结论的严重程度。
 *
 * `block` 是"现在点下去一定失败"，`warn` 是"装得上但会撞、或者过几天才出问题"。
 * 分了级才敢禁按钮 —— 只有必然会失败的才该拦人。
 */
export type CheckLevel = 'block' | 'warn';

/**
 * 一条预检结论。`detail` 说清"谁跟谁撞"，`fix` 说清"改什么才能过去" —— 两段都由
 * 后端给：它才知道是哪个容器占了端口、哪两段网段重叠。前端只负责排版和上色。
 */
export type Check = {
  level: CheckLevel;
  title: string;
  detail: string;
  fix: string;
  /** 有它 = 后端认为这件事能一键修，界面给按钮而不是让人去 SSH。 */
  action?: {
    /** 目前只有 `create_network`。 */
    kind: string;
    /** 动作参数（网络名）。 */
    arg: string;
    /** 按钮文案，后端给 —— 它才知道要建的是哪张网。 */
    label: string;
  };
};

/**
 * 建一张 docker 网络（已经存在当成功）。
 *
 * 只用于修「compose 里 external: true、机器上却没这张网」—— 那一步必然失败，
 * 而修法只有补一张同名网络，没有需要人做选择的地方。实现放在 docker 那边：
 * Docker 页的「新建网络」用的是同一个接口。
 */
export { createNetwork } from '../docker/_api';

export type InstallPlan = {
  app: string;
  name: string;
  network: string;
  image: string;
  /** 渲染好的 compose，**密码已遮成 `******`**。 */
  compose: string;
  script: string;
  /** 会在部署目录里建的子目录。 */
  volumes: string[];
  /** 部署前检查：端口、内网、重名。 */
  checks: Check[];
  /** `checks` 里有阻塞项。后端也会在 install 时同样拦一次，这里只管界面。 */
  blocked: boolean;
  dir: string;
};

export type InstallResult = {
  job: DeployJob;
  run: DeployRun;
};

/** 列表里挑文案：清单里的每个字符串都有中英两版，后端不猜前端用什么语言。 */
export function localized(zh: string, en: string): string {
  return i18n.language.startsWith('zh') ? zh : en;
}

export async function fetchApps(): Promise<MarketApp[]> {
  const res = await get<MarketApp[]>('/app/list');
  if (!res.success || !res.data) throw new Error(res.message || i18n.t('market.err.load'));
  return res.data;
}

export async function planApp(opts: InstallOptions): Promise<InstallPlan> {
  const res = await post<InstallPlan>('/app/plan', opts);
  if (!res.success || !res.data) throw new Error(res.message || i18n.t('market.err.plan'));
  return res.data;
}

export async function installApp(opts: InstallOptions): Promise<InstallResult> {
  const res = await post<InstallResult>('/app/install', opts);
  if (!res.success || !res.data) throw new Error(res.message || i18n.t('market.err.install'));
  return res.data;
}
