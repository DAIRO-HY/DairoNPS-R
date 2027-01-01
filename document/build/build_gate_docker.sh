#!/bin/bash

# 进入项目根目录
cd "$(dirname "$0")/../.."

# 获取版本号
#version=$(grep -oP '(?<=version = ")[^"]+' ./DairoGATE/Cargo.toml)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' ./DairoGATE/Cargo.toml)

mkdir ./build/amd64
mkdir ./build/arm64
cp ./build/DairoGATE-linux-amd64-$version ./build/amd64/DairoGATE
cp ./build/DairoGATE-linux-arm64-$version ./build/arm64/DairoGATE

#github登录票据
github_token=$GITHUB_TOKEN

#docker用户名
docker_user=$DOCKER_USER
docker_pwd=$DOCKER_PASSWORD

#项目名
projectName="DairoGATE"


#---------------------------------------上传Docker镜像-----------------------------------------
echo "正在打包Docker镜像..."
cp ./document/build/gate_dockerfile/Dockerfile ./

docker login -u $docker_user --password $docker_pwd

#前提条件
#创建新的 builder
docker buildx create --name mybuilder --driver docker-container --use
docker buildx inspect --bootstrap
#项目从DairoNPS改名为DairoGATE,过渡期内同时推送旧的镜像名dairo-nps,使用旧镜像名的用户也能更新
docker buildx build --platform linux/amd64,linux/arm64 -t $docker_user/dairo-gate:$version -t $docker_user/dairo-nps:$version --push .
#docker push $docker_user/dairo-gate:$version
docker logout

rm Dockerfile

echo "---------------------------------------docker镜像推送完成--------------------------------------"
