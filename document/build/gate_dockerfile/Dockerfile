FROM ubuntu:22.04

ARG TARGETARCH

RUN mkdir /app
WORKDIR /app

COPY ./build/$TARGETARCH/DairoGATE /app/DairoGATE

#授权可执行
RUN chmod +x DairoGATE

#启动脚本
ENTRYPOINT /app/DairoGATE
