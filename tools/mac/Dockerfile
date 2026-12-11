# rm1-llm classic Mac service (plan C12, specs/mac.md): Infinite Mac in a headless Chromium.
# Runs under gVisor (runsc) on its own Docker network that can't reach the LAN: see
# install-host.sh. Separate from the web renderer (tools/web/) on purpose.
FROM mcr.microsoft.com/playwright/python:v1.55.0-noble
RUN pip install --no-cache-dir --break-system-packages --root-user-action=ignore --disable-pip-version-check \
    "playwright==1.55.0" "numpy>=2"
# The browser profile (Infinite Mac's "Saved HD" lives in it): a named volume, which Docker
# fills from this empty, pwuser-owned directory the first time.
RUN mkdir /profile && chown pwuser:pwuser /profile
# The service mounts tools/mac/ over /app (read-only); this copy is the fallback.
COPY mac.py keytime.py /app/
USER pwuser
EXPOSE 8093
CMD ["python3", "/app/mac.py", "--port", "8093"]
