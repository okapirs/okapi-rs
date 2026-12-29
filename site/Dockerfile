# Builds and serves the website. The build context is the root of the repository:
#
#     docker build -f site/Dockerfile -t okapi-rs-site .

FROM python:3.14-alpine AS build
WORKDIR /src
COPY assets/icon.svg assets/
COPY site site
RUN python3 site/build.py

FROM nginx:1.29-alpine
COPY site/nginx.conf /etc/nginx/conf.d/default.conf
COPY --from=build /src/site/dist /usr/share/nginx/html
EXPOSE 80
HEALTHCHECK --interval=10s --timeout=3s --start-period=5s CMD wget -qO /dev/null http://127.0.0.1/ || exit 1
