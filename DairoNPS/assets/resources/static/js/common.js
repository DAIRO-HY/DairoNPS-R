// 仿java
String.prototype.startWith = function (str) {
    if (str == null || str == "" || this.length == 0
        || str.length > this.length)
        return false;
    if (this.substr(0, str.length) == str)
        return true;
    else
        return false;
    return true;
};

// 仿java
String.prototype.endWith = function (str) {
    if (str == null || str == "" || this.length == 0
        || str.length > this.length)
        return false;
    if (this.substring(this.length - str.length) == str)
        return true;
    else
        return false;
    return true;
};

/**
 * 转义HTML特殊字符,显示用户或外部输入的内容(例如代理访问的域名)时使用
 */
function escapeHtml(value) {
    return String(value ?? "").replace(/[&<>"']/g, it => ({"&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;"})[it])
}

Date.prototype.format = function (pattern = "yyyy-MM-dd hh:mm:ss") {
    const o = {
        "M+": this.getMonth() + 1, // month
        "d+": this.getDate(), // day
        "h+": this.getHours(), // hour
        "m+": this.getMinutes(), // minute
        "s+": this.getSeconds(), // second
        "q+": Math.floor((this.getMonth() + 3) / 3), // quarter
        "S": this.getMilliseconds()
        // millisecond
    };

    if (/(y+)/.test(pattern)) {
        pattern = pattern.replace(RegExp.$1, (this.getFullYear() + "")
            .substr(4 - RegExp.$1.length));
    }

    for (var k in o) {
        if (new RegExp("(" + k + ")").test(pattern)) {
            pattern = pattern.replace(RegExp.$1, RegExp.$1.length == 1 ? o[k] :
                ("00" + o[k]).substr(("" + o[k]).length));
        }
    }
    return pattern;
}

$(function () {
    initGlobelData()
    initDropdown()
    if ($(".app-sidebar").length > 0) {
        initTopBar();
    }
});

/**
 * ajax请求失败通用处理
 * @param res
 */
const $ajaxFail = function (res) {
    const data = res.responseJSON
    if (data.code === 1) {
        window.location.href = "/admin/login"
    } else {
        alert(data.msg)
    }
}

/**
 * 退出登录
 */
function logout() {
    $.ajax({
        url: "/admin/login/logout",
        type: "POST"
    }).fail($ajaxFail).done((data) => {
        window.location.href = "/admin/login"
    })
}

/**
 * 重置账户
 */
function reinit() {
    $.ajax({
        url: "/admin/index/reinit",
        type: "POST"
    }).fail($ajaxFail).done((data) => {
        window.location.href = "/admin/login"
    })
}

function getParam(key,def = "") {

    // 获取当前页面的 URL
    const urlParams = new URLSearchParams(window.location.search);

    // 获取单个参数值
    const value = urlParams.get(key);
    if (value == null) {
        return def
    }
    return value
}

/**
 * 初始化dropdown数据
 */
function initDropdown(){
    $("select[dropdown-tag]").each((_,obj)=>{
        const $obj = $(obj)
        const tag = $obj.attr("dropdown-tag")
        $.ajaxByData("/api/common/dropdown/" + tag).sync().success(data=>{
            data.forEach(item=>{
                $obj.append(`<option value="${item.value}">${item.label}</option>`)
            })
        }).get()
    })
}

function initGlobelData(){
    $.ajaxByData("/api/common/global").sync().success(data=>{
        if(data.isNeedRestart){
            $("#restartDiv").show();
        } else {
            $("#restartDiv").hide();
        }
        
        if (data.version) {
            $("#appVersion").text("v" + data.version)
        }
        if(data.isRestarting){
            $("#restartingDiv").show();
        } else {
            $("#restartingDiv").hide();
        }
    }).get()
}

/**
 * 重启服务
 */
function onRestartClick(){
    if (!confirm("重启可能需要花几秒的时间，确定重启?")) {
        return
    }
    $.ajaxByData("/api/common/restart").sync().success(data=>{
        initGlobelData()
    }).put()
}
/**
 * 图表配色（深色主题）
 */
const CHART_IN_COLOR = "#22D3EE"
const CHART_OUT_COLOR = "#A78BFA"
if (window.Chart) {
    Chart.defaults.color = "#93A4BD"
    Chart.defaults.borderColor = "#16263D"
    Chart.defaults.font.family = 'ui-monospace, SFMono-Regular, Menlo, Consolas, monospace'
    Chart.defaults.font.size = 11
    Chart.defaults.plugins.legend.display = false
    Chart.defaults.plugins.tooltip.backgroundColor = "rgba(10,20,36,.95)"
    Chart.defaults.plugins.tooltip.borderColor = "#24395A"
    Chart.defaults.plugins.tooltip.borderWidth = 1
    Chart.defaults.plugins.tooltip.titleColor = "#E6EDF7"
    Chart.defaults.plugins.tooltip.bodyColor = "#E6EDF7"
    Chart.defaults.plugins.tooltip.padding = 10
}

/**
 * 曲线下方的渐变填充
 * @param color 线的颜色(#RRGGBB)
 */
function chartGradient(color) {
    return (ctx) => {
        const area = ctx.chart.chartArea
        if (!area) {
            return "transparent"
        }
        const g = ctx.chart.ctx.createLinearGradient(0, area.top, 0, area.bottom)
        g.addColorStop(0, color + "59")
        g.addColorStop(1, color + "00")
        return g
    }
}
