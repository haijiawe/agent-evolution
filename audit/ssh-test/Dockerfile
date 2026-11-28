FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update \
 && apt-get install -y --no-install-recommends openssh-server ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && mkdir -p /run/sshd /home/hearth \
 && useradd -m -s /bin/sh hearth \
 && chown -R hearth:hearth /home/hearth
RUN printf '%s\n' \
  'Port 22' \
  'ListenAddress 0.0.0.0' \
  'PasswordAuthentication no' \
  'KbdInteractiveAuthentication no' \
  'PubkeyAuthentication yes' \
  'PermitRootLogin no' \
  'AllowUsers hearth' \
  'X11Forwarding no' \
  'AllowTcpForwarding no' \
  'AllowAgentForwarding no' \
  'PrintMotd no' \
  'Subsystem sftp internal-sftp' \
  > /etc/ssh/sshd_config
EXPOSE 22
CMD ["/usr/sbin/sshd", "-D", "-e"]
