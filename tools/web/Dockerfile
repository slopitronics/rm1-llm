# rm1-llm web rendering service (plan C5, specs/web.md). Runs under gVisor (runsc) on a Docker
# network that can't reach the LAN: see install-host.sh. Playwright's image brings Chromium.
FROM mcr.microsoft.com/playwright/python:v1.55.0-noble
# The image brings Chromium for this Playwright version; the Python package must match it.
RUN pip install --no-cache-dir --break-system-packages --root-user-action=ignore --disable-pip-version-check \
    "playwright==1.55.0" "pillow>=10" "numpy>=2"
# The service mounts tools/web/ over /app (read-only); this copy is the fallback.
COPY browse.py /app/browse.py
USER pwuser
EXPOSE 8091
CMD ["python3", "/app/browse.py", "--port", "8091"]
