import { get } from '../../../lib/api';
import type { ContainerInfo, DockerStatus, SysInfo } from './types';

/**
 * 首页数据。sys 是这一页的底座，失败才叫失败；容器列表和 Docker 状态在没装
 * Docker 的机器上**必然失败** —— 那是正常状态，不是故障，降级成空列表 +
 * available: false，页面照常渲染，只是少一个容器区、多一条安装引导。
 * 之前这里用 Promise.all 一荣俱荣一损俱损，裸机上首页永远停在骨架屏。
 */
export async function fetchMonitorData() {
  const [sys, containers, docker] = await Promise.all([
    get<SysInfo>('/system/overview'),
    get<{ containers: ContainerInfo[] }>('/service/list'),
    get<DockerStatus>('/service/status'),
  ]);

  if (!sys.success || !sys.data) throw new Error(sys.message || 'Failed to load system');

  const dockerSt: DockerStatus =
    docker.success && docker.data
      ? docker.data
      : { available: false, version: '', compose_available: false, compose_version: '' };

  return {
    sys: sys.data,
    containers:
      containers.success && containers.data && dockerSt.available
        ? containers.data.containers
        : [],
    docker: dockerSt,
  };
}

export type { ContainerInfo, DockerStatus, SysInfo } from './types';
