#!/bin/bash

# 进入项目根目录
cd "$(dirname "$0")/../.."


#github登录票据
github_token=$GITHUB_TOKEN

#项目名
projectName="DairoNPS-R"

repo="DAIRO-HY/$projectName"
branch="main"

# 获取版本号
#Linux使用
#npc_version=$(grep -oP '(?<=version = ")[^"]+' ./lib_npc/Cargo.toml)

#Mac使用
npc_version=$(sed -n 's/^version = "\(.*\)"/\1/p' ./lib_npc/Cargo.toml)

# 获取版本号
#Linux使用
#gate_version=$(grep -oP '(?<=version = ")[^"]+' ./DairoGATE/Cargo.toml)

#Mac使用
gate_version=$(sed -n 's/^version = "\(.*\)"/\1/p' ./DairoGATE/Cargo.toml)

tag_name="gate_${gate_version}<==>npc_${npc_version}"

#---------------------------------------创建标签----------------------------------------
echo "正在创建标签..."

#删除本地已经存在的标签
git tag -d $tag_name

#删除远程标签
git push origin --delete tag $tag_name

git tag $tag_name
git push origin $tag_name


#github api公共参数(--fail: 请求失败时返回非0; 超时避免卡住)
api_curl(){
  curl -sS -L --fail --connect-timeout 20 --max-time 600 \
    -H "Accept: application/vnd.github+json" \
    -H "Authorization: Bearer $GITHUB_TOKEN" \
    -H "X-GitHub-Api-Version: 2026-03-10" \
    "$@"
}

#---------------------------------------删除之前所有的Release:latest----------------------------------
#查询所有名为latest的Release的id(包括草稿),每行一个
get_latest_release_ids(){
  api_curl "https://api.github.com/repos/${repo}/releases?per_page=100" | jq -r '.[] | select(.name=="latest") | .id'
}

echo "正在删除之前的Release:latest..."
old_release_ids=$(get_latest_release_ids) || { echo "查询Release失败"; exit 1; }
for id in $old_release_ids; do
  echo "删除Release:$id"
  #只删除Release和里面的文件,标签保留
  api_curl -X DELETE "https://api.github.com/repos/${repo}/releases/${id}" || { echo "删除Release:$id 失败"; exit 1; }
done

#---------------------------------------创建新的Release:latest----------------------------------
echo "正在创建Release:latest..."
create_release_api_response=$(api_curl -X POST \
  "https://api.github.com/repos/${repo}/releases" \
  -d "{\"tag_name\":\"${tag_name}\",\"target_commitish\":\"${branch}\",\"name\":\"latest\",\"body\":\"本次发布版本:${tag_name}\",\"draft\":false,\"prerelease\":false,\"generate_release_notes\":false}") \
  || { echo "创建Release失败"; exit 1; }
echo "创建Release结果:${create_release_api_response}" >> push_github_tag.log
release_id=$(echo "$create_release_api_response" | jq -r '.id')
if [ -z "$release_id" ] || [ "$release_id" = "null" ]; then
  echo "创建Release失败,没有拿到id"
  exit 1
fi
echo release_id:$release_id

#---------------------------------------上传编译好的二进制文件----------------------------------
#上传失败的文件数
upload_fail_count=0

#上传文件,文件不存在时跳过
upload_file(){
  file_name="./build/$1"
  if [ ! -f "$file_name" ]; then
    echo "文件不存在,跳过:$file_name"
    return
  fi
  echo "正在上传编译好的二进制文件:$1..."
  upload_file_api_response=$(api_curl -X POST \
      -H "Content-Type: application/octet-stream" \
      "https://uploads.github.com/repos/${repo}/releases/${release_id}/assets?name=$1" \
      --data-binary "@$file_name")
  if [ $? -ne 0 ]; then
    echo "上传失败:$1"
    upload_fail_count=$((upload_fail_count + 1))
  fi
  echo "上传文件$1结果:${upload_file_api_response}" >> push_github_tag.log
}

upload_file "DairoGATE-linux-amd64-$gate_version"
upload_file "DairoGATE-linux-arm64-$gate_version"
upload_file "DairoGATE-mac-darwin-aarch64-$gate_version"
upload_file "DairoGATE-mac-darwin-amd64-$gate_version"

upload_file "DairoNPC-$npc_version.apk"
upload_file "DairoNPC-linux-amd64-$npc_version"
upload_file "DairoNPC-linux-arm64-$npc_version"
upload_file "DairoNPC-mac-darwin-aarch64-$npc_version"
upload_file "DairoNPC-mac-darwin-amd64-$npc_version"

#有文件上传失败时让Jenkins构建失败
if [ $upload_fail_count -gt 0 ]; then
  echo "有${upload_fail_count}个文件上传失败"
  exit 1
fi
echo "发布完成"
